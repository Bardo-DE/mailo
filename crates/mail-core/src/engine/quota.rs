//! How much of an IMAP account's storage is used, from its engine: the backend's quota walk
//! ([`mail_proto::backend::Quota`]) on a connection of its own, signed in as every walk is.

use super::AccountEngine;
use crate::runtime::{RuntimeError, drive};
use mail_proto::Storage;
use mail_proto::backend::ImapBackend;
use tokio_util::sync::CancellationToken;

impl AccountEngine<ImapBackend> {
    /// The account's storage as the server counts it: `None` when the server offers no quota.
    ///
    /// With a fresh token, and once more with a new one if the server refuses it, as a search is
    /// run.
    pub async fn quota_imap(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Option<Storage>, RuntimeError> {
        let used = self.server.walk(|backend, line| {
            let cancel = cancel.clone();
            Box::pin(async move { drive(&mut backend.quota(), line, &cancel).await })
        });
        Ok(used.await?)
    }
}
