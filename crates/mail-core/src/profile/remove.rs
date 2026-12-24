//! Removing a Profile from this computer: its folder (mail database, blobs, settings, Spaces and
//! window state), then its line in the registry.
//!
//! What a Profile keeps outside its folder is in the keyring, under its own service
//! (`Profile::signing_service`). Accounts' sign-ins are forgotten by removing each account, which
//! only the Profile's own run does, so a Profile with an account on a server is refused; so is one
//! with private keys, which nothing could name once its database is gone. The privacy relay's key,
//! which no database row records, is forgotten here. Local folders have no sign-in and do not
//! hold a Profile back: their mail goes with the folder.
//!
//! The default Profile is never removed, nor the one this run is over, nor one another run is over:
//! every run over a Profile holds its lock shared ([`super::enter`]), and removal takes it alone,
//! from before the checks until the Profile is forgotten. The lock file beside the folder stays,
//! empty: unlinking one lets a process hold the inode being deleted while another locks a new file
//! at the path.
//!
//! The registry records the removal before anything is deleted. One found begun is checked like
//! any other when its database is there and opens, and otherwise finished on what is left.

use super::{ProfileError, Registry, in_use_lock, label};
use crate::error::CoreError;
use crate::lock;
use mail_auth::Vault;
use mail_domain::signing::SigningKeyRef;
use mail_logic::profile::{Home, Profile, ProfileId, Roots};
use mail_store::Store;
use std::path::{Path, PathBuf};

/// How far a Profile's removal has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Untouched,
    /// Begun and stopped: the folder may be half gone.
    Begun,
}

/// Mail kept on this computer alone: a local account and how many messages it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalMail {
    pub address: String,
    pub messages: u64,
}

/// What removing a Profile deletes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaving {
    pub profile: Profile,
    pub folder: PathBuf,
    /// Its local folders' mail, which is nowhere else. Empty when there is no database to read.
    pub local: Vec<LocalMail>,
    pub stage: Stage,
}

/// What removing the Profile `id` would delete, or why it may not be removed. `current` is the
/// Profile this run is over. Deletes nothing.
pub async fn leaving(
    roots: &Roots,
    id: &ProfileId,
    current: &ProfileId,
) -> Result<Leaving, CoreError> {
    let (_alone, leaving) = claim(roots, id, current).await?;
    Ok(leaving)
}

/// Take the Profile `id` for removal: hold its lock alone, then check it. The hold is returned,
/// to be kept until the removal is done.
async fn claim(
    roots: &Roots,
    id: &ProfileId,
    current: &ProfileId,
) -> Result<(lock::Held, Leaving), CoreError> {
    let unknown = || ProfileError::Unknown(id.to_string());
    let registry = Registry::load(&roots.data)?;
    let profile = registry.get(id).ok_or_else(unknown)?;
    if profile.home() == Home::Legacy {
        return Err(ProfileError::DefaultStays.into());
    }
    let name = label(profile).to_owned();
    // Before the lock: this run holds its own Profile's, and would read as another mailo.
    if id == current {
        return Err(ProfileError::Current(name).into());
    }
    let alone = lock::exclude(&in_use_lock(&roots.data, id)).map_err(|why| match why {
        lock::Error::Taken => ProfileError::InUse(name),
        other => ProfileError::Lock(other.to_string()),
    })?;
    // Read again under the lock: another removal may have finished since.
    let registry = Registry::load(&roots.data)?;
    let profile = registry.get(id).ok_or_else(unknown)?;
    let folder = profile.data_dir(roots);
    // What is deleted below is this and nothing else: an id is eight hex digits, never a path.
    assert_eq!(folder, roots.data.join("profiles").join(id.as_str()));
    // Before the database is opened, which would follow a link.
    is_folder(&folder)?;
    let stage = if registry.is_removing(id) {
        Stage::Begun
    } else {
        Stage::Untouched
    };
    let db = profile.db(roots);
    // Only a database that is there is opened: looking must not make one.
    let local = if db.try_exists().map_err(CoreError::at(&db))? {
        match Store::open(&db).await {
            Ok(store) => {
                let found = inspect(&store, profile).await;
                store.close().await;
                found?
            }
            // A removal stopped half way may have left half a database, with nothing to ask it.
            Err(why) if stage == Stage::Begun => {
                log::warn!("what is left of {} does not open: {why}", db.display());
                Vec::new()
            }
            Err(why) => return Err(why.into()),
        }
    } else {
        Vec::new()
    };
    let leaving = Leaving {
        profile: profile.clone(),
        folder,
        local,
        stage,
    };
    Ok((alone, leaving))
}

/// Remove the Profile `id`, or say why not: [`leaving`]'s checks, then the privacy relay's key,
/// its folder and its line in the registry. `secrets` is the vault of that Profile. What was
/// removed is returned.
pub async fn remove(
    roots: &Roots,
    id: &ProfileId,
    current: &ProfileId,
    secrets: &Vault,
) -> Result<Leaving, CoreError> {
    let (_alone, leaving) = claim(roots, id, current).await?;
    let present = is_folder(&leaving.folder)?;
    // A Profile with no folder was never run over, so it has nothing in the keyring. First, so
    // that a keyring which does not answer leaves the Profile as it was.
    if present {
        secrets
            .delete_signing_key(&SigningKeyRef::privacy_relay())
            .await?;
    }
    Registry::begin_remove(&roots.data, id)?;
    if present {
        std::fs::remove_dir_all(&leaving.folder).map_err(CoreError::at(&leaving.folder))?;
    }
    Registry::finish_remove(&roots.data, id)?;
    Ok(leaving)
}

/// Whether `path` is a folder: false when there is nothing there, an error when there is anything
/// else. A symlink is something else, wherever it points.
fn is_folder(path: &Path) -> Result<bool, CoreError> {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => Ok(true),
        Ok(_) => Err(ProfileError::NotAFolder(path.to_path_buf()).into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(CoreError::at(path)(e)),
    }
}

/// Refuse a store that still has accounts on a server or private keys, and count the mail of its
/// local folders.
async fn inspect(store: &Store, profile: &Profile) -> Result<Vec<LocalMail>, CoreError> {
    let name = label(profile).to_owned();
    let id = profile.id().clone();
    let mut read = store.read().await?;
    let accounts = mail_store::account::list(&mut read).await?;
    if mail_store::account::count(&mut read).await? != accounts.len() as u64 {
        return Err(ProfileError::UnreadableAccount(name).into());
    }
    let (server, local): (Vec<_>, Vec<_>) = accounts
        .into_iter()
        .partition(|account| account.plan.incoming.caps().has_server);
    if !server.is_empty() {
        return Err(ProfileError::HasAccounts {
            name,
            id,
            addresses: server.into_iter().map(|a| a.plan.address).collect(),
        }
        .into());
    }
    let openpgp: Vec<String> = mail_store::key::pgp::with_secret(&mut read)
        .await?
        .iter()
        .map(|key| key.fingerprint.to_string())
        .collect();
    let smime: Vec<String> = mail_store::key::smime::with_secret(&mut read)
        .await?
        .iter()
        .map(|cert| cert.fingerprint.to_string())
        .collect();
    if !openpgp.is_empty() || !smime.is_empty() {
        return Err(ProfileError::HasPrivateKeys {
            name,
            id,
            openpgp,
            smime,
        }
        .into());
    }
    let mut kept = Vec::with_capacity(local.len());
    for account in local {
        let address = account.plan.address;
        let standing = crate::offline::standing(
            None,
            &mut read,
            &[(account.id, address.clone())],
            None,
            None,
        )
        .await?;
        let messages = standing.iter().map(|one| one.counted.messages).sum();
        kept.push(LocalMail { address, messages });
    }
    Ok(kept)
}

#[cfg(test)]
#[path = "remove_tests.rs"]
mod tests;
