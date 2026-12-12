//! What the client calls in `crate::contacts`, over its store (file `contacts`).

use crate::client::CallError;
use crate::client::Client;
use mail_logic::contacts::*;

/// What the client calls in `crate::contacts`.
#[derive(Clone, Copy, Debug)]
pub struct Contacts<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::contacts`, over this client's store.
    pub fn book(&self) -> Contacts<'_> {
        Contacts(self)
    }
}

impl Contacts<'_> {
    /// `crate::contacts::export`.
    pub async fn export(&self) -> Result<String, CallError> {
        crate::contacts::export(self.0.store()).map_err(crate::client::CallError::from)
    }

    /// `crate::contacts::import`.
    pub async fn import(&self, bytes: &[u8]) -> Result<Imported, CallError> {
        crate::contacts::import(self.0.store(), bytes).await.map_err(crate::client::CallError::from)
    }
}
