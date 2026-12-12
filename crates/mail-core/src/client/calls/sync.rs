//! What the client calls in `crate::sync`, over its store (file `sync`).

use crate::client::Client;
use mail_domain::AccountId;

/// What the client calls in `crate::sync`.
#[derive(Clone, Copy, Debug)]
pub struct Sync<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::sync`, over this client's store.
    pub fn sync(&self) -> Sync<'_> {
        Sync(self)
    }
}

impl Sync<'_> {
    /// `crate::sync::local_accounts`.
    pub async fn local_accounts(&self) -> Vec<AccountId> {
        crate::sync::local_accounts(self.0.store()).await
    }
}
