//! What the client calls in `crate::folder`, over its store (file `folder`).

use crate::client::Client;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::folder::*;
use mail_domain::*;

/// What the client calls in `crate::folder`.
#[derive(Clone, Copy, Debug)]
pub struct Folder<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::folder`, over this client's store.
    pub fn folder(&self) -> Folder<'_> {
        Folder(self)
    }
}

impl Folder<'_> {
    /// `crate::folder::change`.
    pub async fn change(
        &self,
        account: AccountId,
        work: FolderWork,
        now: Timestamp,
    ) -> Result<Applied, Refusal> {
        self.0
            .on_runtime(async move |client| {
                let accounts = client
                    .shared_mail()
                    .roster()
                    .await
                    .map_err(|e| Refusal::Store(e.to_string()))?;
                crate::folder::change(client.store(), &accounts, account, work, now).await
            })
            .await
    }
}
