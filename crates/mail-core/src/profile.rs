//! Which Profiles there are: `profiles.json` in the data directory, read and written.
//!
//! A Profile, its id and where it keeps what is its own are `mail_logic::profile`. The registry
//! stays whole here: splitting the list from the file would leave two types for one idea.
//!
//! Which Profiles there are is kept in `profiles.json` in the data directory ([`Registry`]). No
//! such file is the ordinary case of one Profile, the default, and reading the registry writes
//! nothing: the file appears when a second Profile is added.
//!
//! Removing one is [`remove`]'s. It is recorded in the registry before anything is deleted, so
//! that a removal stopped half way (the folder half deleted) is known: such a Profile is not run
//! over ([`enter`]), and removing it again finishes.
//!
//! Every edit reads the file afresh, changes it and writes it while holding `profiles.lock`, so
//! that two runs editing at once both keep what they did. Reading needs no lock: the file is
//! replaced by a rename.
//!
//! A run over a Profile other than the default holds that Profile's lock shared for as long as it
//! runs ([`enter`]), and removing the Profile takes it alone, so one in use is not removed.

pub mod remove;

use crate::config::write_json;
use crate::error::CoreError;
use crate::lock;
use mail_logic::profile::{Profile, ProfileId};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The registry's file, in the data directory.
pub const FILE_NAME: &str = "profiles.json";

/// Held alone while the registry is edited.
const EDIT_LOCK: &str = "profiles.lock";

/// The newest `profiles.json` this build reads. A newer one is refused rather than read and
/// written back without what it added.
const VERSION: u32 = 1;

/// `profiles.json` as it is written. Every field has a default, so a later field reads against
/// an older file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct File {
    version: u32,
    profiles: Vec<Profile>,
    /// Profiles whose removal began and has not finished.
    removing: Vec<ProfileId>,
}

impl Default for File {
    fn default() -> Self {
        Self {
            version: VERSION,
            profiles: Vec::new(),
            removing: Vec::new(),
        }
    }
}

impl File {
    /// The default Profile first, whether or not the file names it, and each id once.
    fn normalized(mut self) -> Self {
        let mut seen = std::collections::BTreeSet::new();
        self.profiles.retain(|profile| {
            let first = seen.insert(profile.id().clone());
            if !first {
                let id = &profile.id();
                log::warn!("{FILE_NAME}: profile {id} is listed twice; keeping the first");
            }
            first
        });
        match self.profiles.iter().position(|p| p.id().is_default()) {
            Some(0) => {}
            Some(at) => {
                let default = self.profiles.remove(at);
                self.profiles.insert(0, default);
            }
            None => self.profiles.insert(0, Profile::default()),
        }
        let mut seen = std::collections::BTreeSet::new();
        // The default Profile is never removed, whatever the file says.
        self.removing
            .retain(|id| !id.is_default() && seen.insert(id.clone()));
        self
    }
}

/// The Profiles there are, as `profiles.json` in a data directory had them when it was read.
#[derive(Debug, Clone)]
pub struct Registry {
    file: File,
}

impl Registry {
    /// The Profiles kept in `data_root`: one, the default, when there is no `profiles.json`.
    /// Writes nothing.
    ///
    /// A file that cannot be read, is not a registry, or was written by a newer mailo is an
    /// error, not one default Profile: that would hide every other Profile, and the next save
    /// would forget them.
    pub fn load(data_root: &Path) -> Result<Self, CoreError> {
        let path = data_root.join(FILE_NAME);
        let file = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<File>(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => File::default(),
            Err(e) => return Err(CoreError::at(&path)(e)),
        };
        if file.version > VERSION {
            return Err(CoreError::from(ProfileError::TooNew {
                path,
                version: file.version,
            }));
        }
        Ok(Self {
            file: file.normalized(),
        })
    }

    /// Change the registry in `data_root`: read afresh, changed by `change` and written, through
    /// a temporary file and a rename, all while no other edit runs. The only way it is written.
    fn edit<T>(
        data_root: &Path,
        change: impl FnOnce(&mut Self) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let _held = lock::wait(&data_root.join(EDIT_LOCK))
            .map_err(|why| ProfileError::Lock(why.to_string()))?;
        let mut registry = Self::load(data_root)?;
        let done = change(&mut registry)?;
        write_json(data_root, FILE_NAME, &registry.file)?;
        Ok(done)
    }

    /// Every Profile, the default first.
    pub fn profiles(&self) -> &[Profile] {
        &self.file.profiles
    }

    pub fn get(&self, id: &ProfileId) -> Option<&Profile> {
        self.file.profiles.iter().find(|p| p.id() == id)
    }

    /// The Profile `text` names: its id in any case, else its name in any case.
    pub fn resolve(&self, text: &str) -> Result<&Profile, CoreError> {
        let by_id = text
            .to_ascii_lowercase()
            .parse::<ProfileId>()
            .ok() // text that is no id may still be a name, tried next
            .and_then(|id| self.get(&id));
        let wanted = text.trim().to_lowercase();
        by_id
            .or_else(|| {
                self.file
                    .profiles
                    .iter()
                    .find(|p| p.name().is_some_and(|n| n.to_lowercase() == wanted))
            })
            .ok_or_else(|| CoreError::from(ProfileError::Unknown(text.to_owned())))
    }

    /// The Profile `text` names, to run over: [`resolve`](Self::resolve), refusing one whose
    /// removal began, since what is left of it is not its mail.
    fn choose(&self, text: &str) -> Result<&Profile, CoreError> {
        let profile = self.resolve(text)?;
        self.not_being_removed(profile.id())?;
        Ok(profile)
    }

    /// Whether the removal of the Profile `id` began and has not finished.
    pub fn is_removing(&self, id: &ProfileId) -> bool {
        self.file.removing.contains(id)
    }

    fn not_being_removed(&self, id: &ProfileId) -> Result<(), CoreError> {
        match self.get(id) {
            Some(profile) if self.is_removing(id) => {
                Err(CoreError::from(ProfileError::BeingRemoved {
                    name: label(profile).to_owned(),
                    id: id.clone(),
                }))
            }
            _ => Ok(()),
        }
    }

    /// Add a new Profile called `name` to the registry in `data_root`, with a folder home and an
    /// id no Profile has.
    pub fn add(data_root: &Path, name: &str) -> Result<Profile, CoreError> {
        Self::edit(data_root, |registry| {
            let name = registry.usable_name(name, None)?;
            let id = loop {
                let id = fresh_id();
                if registry.get(&id).is_none() && !registry.file.removing.contains(&id) {
                    break id;
                }
            };
            let profile = Profile::named(id, name);
            registry.file.profiles.push(profile.clone());
            Ok(profile)
        })
    }

    /// Call the Profile `id` `name`, in the registry in `data_root`.
    pub fn rename(data_root: &Path, id: &ProfileId, name: &str) -> Result<(), CoreError> {
        Self::edit(data_root, |registry| {
            let name = registry.usable_name(name, Some(id))?;
            registry.not_being_removed(id)?;
            let profile = registry
                .file
                .profiles
                .iter_mut()
                .find(|p| p.id() == id)
                .ok_or_else(|| CoreError::from(ProfileError::Unknown(id.to_string())))?;
            profile.rename(name);
            Ok(())
        })
    }

    /// `name` trimmed, if it can name a Profile other than `except`: not blank, not something
    /// [`resolve`](Self::resolve) would read as an id, and no other Profile's name.
    fn usable_name(&self, name: &str, except: Option<&ProfileId>) -> Result<String, CoreError> {
        let name = name.trim();
        if name.is_empty() || name.to_ascii_lowercase().parse::<ProfileId>().is_ok() {
            return Err(CoreError::from(ProfileError::NameUnusable(name.to_owned())));
        }
        let lower = name.to_lowercase();
        let taken =
            self.file.profiles.iter().any(|p| {
                Some(p.id()) != except && p.name().is_some_and(|n| n.to_lowercase() == lower)
            });
        if taken {
            return Err(CoreError::from(ProfileError::NameTaken(name.to_owned())));
        }
        Ok(name.to_owned())
    }

    /// Record that the Profile `id` is being removed. It stays listed until
    /// [`finish_remove`](Self::finish_remove).
    fn begin_remove(data_root: &Path, id: &ProfileId) -> Result<(), CoreError> {
        if id.is_default() {
            return Err(CoreError::from(ProfileError::DefaultStays));
        }
        Self::edit(data_root, |registry| {
            if registry.get(id).is_none() {
                return Err(CoreError::from(ProfileError::Unknown(id.to_string())));
            }
            if !registry.file.removing.contains(id) {
                registry.file.removing.push(id.clone());
            }
            Ok(())
        })
    }

    /// Forget the Profile `id`, whose removal is done.
    fn finish_remove(data_root: &Path, id: &ProfileId) -> Result<(), CoreError> {
        if id.is_default() {
            return Err(CoreError::from(ProfileError::DefaultStays));
        }
        Self::edit(data_root, |registry| {
            registry.file.profiles.retain(|p| p.id() != id);
            registry.file.removing.retain(|r| r != id);
            Ok(())
        })
    }
}

/// A run's hold on the Profile it is over: while any is held the Profile is not removed. The
/// kernel lets it go when the process ends, however it ends.
#[derive(Debug)]
pub struct InUse {
    _held: lock::Held,
}

/// The lock a run over the Profile `id` holds shared, and its removal alone. Beside the Profile's
/// folder rather than in it, so that the folder can be deleted while it is held.
fn in_use_lock(data_root: &Path, id: &ProfileId) -> PathBuf {
    data_root.join("profiles").join(format!("{id}.lock"))
}

/// The Profile `text` names (its id or its name), for a run to go over, and for one that is not
/// the default the hold that says so, to be kept until the process ends. A Profile being removed
/// is refused.
pub fn enter(data_root: &Path, text: &str) -> Result<(Profile, Option<InUse>), CoreError> {
    let found = Registry::load(data_root)?.choose(text)?.clone();
    let id = found.id();
    if id.is_default() {
        return Ok((found, None));
    }
    let held = lock::share(&in_use_lock(data_root, id)).map_err(|why| match why {
        lock::Error::Taken => ProfileError::Claimed(label(&found).to_owned()),
        other => ProfileError::Lock(other.to_string()),
    })?;
    // Read again: the Profile may have been removed between the reading above and the hold.
    let profile = Registry::load(data_root)?.choose(id.as_str())?.clone();
    Ok((profile, Some(InUse { _held: held })))
}

/// What a Profile is called where its name is wanted: the name it was given, else its id, which
/// for the default Profile is `default`.
pub fn label(profile: &Profile) -> &str {
    // Only a Profile nobody named has no name, and its id is what names it.
    profile.name().unwrap_or(profile.id().as_str())
}

/// A new id, from random bytes.
fn fresh_id() -> ProfileId {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    ProfileId::from_random(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Why a profile could not be named, made, run over or removed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProfileError {
    /// A Profile was named by its id or its name and there is none like it.
    #[error("no profile {0:?}")]
    Unknown(String),
    #[error("{0:?} cannot name a profile: a name is not blank and not a profile id")]
    NameUnusable(String),
    #[error("another profile is already called {0:?}")]
    NameTaken(String),
    #[error("the default profile is the install in place, and cannot be removed")]
    DefaultStays,
    #[error("profile {name:?} is being removed")]
    BeingRemoved { name: String, id: ProfileId },
    /// Another mailo holds the Profile alone, to see whether it can be removed or to remove it.
    #[error("another mailo is checking or removing profile {0:?}; try again in a moment")]
    Claimed(String),
    #[error("profile {0:?} is the one this run is over")]
    Current(String),
    #[error("profile {0:?} is in use by another mailo; close it first")]
    InUse(String),
    #[error("a profile could not be locked: {0}")]
    Lock(String),
    #[error("profile {name:?} still has accounts: {}", .addresses.join(", "))]
    HasAccounts {
        name: String,
        id: ProfileId,
        addresses: Vec<String>,
    },
    /// An account that is stored and will not read, so its saved sign-in cannot be cleared.
    #[error("profile {0:?} holds an account this mailo cannot read")]
    UnreadableAccount(String),
    /// Keys whose private half is in the keyring, by fingerprint: deleting the Profile would
    /// leave them there with nothing that names them.
    #[error("profile {name:?} still has private keys in the keyring")]
    HasPrivateKeys {
        name: String,
        id: ProfileId,
        openpgp: Vec<String>,
        smime: Vec<String>,
    },
    /// Where a Profile's folder should be there is something else, a symlink included, which is
    /// not followed.
    #[error("{} is not a folder, so nothing is deleted", .0.display())]
    NotAFolder(PathBuf),
    /// `profiles.json` of a later version, which this build would write back without what the
    /// version added.
    #[error("{}: written by a newer mailo (version {version})", .path.display())]
    TooNew { path: PathBuf, version: u32 },
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod tests;
