//! Removing an account from this computer: its saved sign-in, then everything the database keeps
//! of it.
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

use mail_logic::account::RemoveError;

use mail_domain::AccountId;
use mail_store::Store;

/// An account that was removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The address it had, for the front-end to say what went.
    pub address: String,
}

/// Remove `account` and everything kept of it here. See the module's words for the order.
pub async fn remove(
    store: &Store,
    secrets: &crate::secrets::Vault,
    account: AccountId,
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
