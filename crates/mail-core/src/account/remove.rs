//! Removing an account from this computer: its saved sign-in, then everything the database keeps
//! of it.
//!
//! The account's outbox turn is taken before anything is touched ([`crate::runtime::turn`]) and
//! held to the end, so that no message is on its way while the person is told the account is
//! removed. One being sent is waited for, briefly; past that nothing is removed, and the person
//! is told why.
//!
//! The secrets go first, every one of the account's in one `Secrets::delete_account`. A sign-in
//! that cannot be forgotten stops the removal before the database is touched, so the account and
//! its mail are still there to try again; the other order would leave a password in the keyring
//! that no account names any more, which nothing would ever find to clean up. A store that
//! refuses part-way may have forgotten some already, and those stay forgotten: the account then
//! asks to sign in again, which is what [`RemoveError::Keyring`] says.
//! The database goes last ([`mail_store::account::remove`]): every row that names the account.
//! The blobs nothing names any more are swept after the store's grace period. Nothing on the
//! server is touched, and keys and certificates stay: they are the user's, not the account's.

use crate::contacts::sources::secret_key;
use crate::runtime::turn::turn;
use mail_logic::account::RemoveError;

use mail_domain::AccountId;
use mail_store::Store;
use mail_store::contact::SourceKind;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The longest a removal waits for a message that is being sent.
const PATIENCE: Duration = Duration::from_secs(15);

/// An account that was removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The address it had, for the front-end to say what went.
    pub address: String,
}

/// Remove `account` and everything kept of it here. See the module's words for the order.
pub async fn remove(
    store: &Store,
    secrets: &mail_auth::Vault,
    account: AccountId,
) -> Result<Removed, RemoveError> {
    remove_within(store, secrets, account, PATIENCE).await
}

/// [`remove`], waiting at most `patience` for the account's turn.
async fn remove_within(
    store: &Store,
    secrets: &mail_auth::Vault,
    account: AccountId,
    patience: Duration,
) -> Result<Removed, RemoveError> {
    let failed = |e: mail_store::StoreError| RemoveError::Store(e.to_string());
    let stored = {
        let mut read = store.read().await.map_err(failed)?;
        mail_store::account::get(&mut read, &account)
            .await
            .map_err(failed)?
            .ok_or(RemoveError::Unknown)?
    };
    if !stored.plan.incoming.caps().has_server {
        return Err(RemoveError::Local);
    }
    // Nothing cancels a removal: the wait ends with the turn or with the patience.
    let cancel = CancellationToken::new();
    let _turn = tokio::time::timeout(patience, turn(store, &account, &cancel))
        .await
        .map_err(|_| RemoveError::Sending)?
        .map_err(|e| RemoveError::Store(e.to_string()))?;
    // The passwords of the address books added under it are kept under their own ids, which
    // nothing names once their rows go with the account's.
    let sources = {
        let mut read = store.read().await.map_err(failed)?;
        mail_store::contact::sources(&mut read)
            .await
            .map_err(failed)?
    };
    for source in sources {
        if !matches!(&source.kind, SourceKind::Server { account: Some(owner), .. } if *owner == account)
        {
            continue;
        }
        let key = secret_key(&source.id).map_err(|e| RemoveError::Store(e.to_string()))?;
        match secrets.delete(&key).await {
            Ok(()) | Err(mail_auth::VaultError::NotFound) => {}
            Err(e) => return Err(RemoveError::Keyring(e.to_string())),
        }
    }
    secrets
        .delete_account(&account)
        .await
        .map_err(|e| RemoveError::Keyring(e.to_string()))?;
    let mut write = store.write().await.map_err(failed)?;
    if !mail_store::account::remove(&mut write, &account)
        .await
        .map_err(failed)?
    {
        return Err(RemoveError::Unknown);
    }
    write.commit().await.map_err(failed)?;
    Ok(Removed {
        address: stored.plan.address,
    })
}

#[cfg(test)]
#[path = "remove_tests.rs"]
mod tests;
