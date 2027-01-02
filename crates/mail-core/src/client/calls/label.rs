//! What the client calls in `crate::label`, over its store (file `label`).

use crate::client::Client;
use crate::label::{Carried, Refusal};
use jiff::Timestamp;
use mail_domain::LabelId;

/// What the client calls in `crate::label`.
#[derive(Clone, Copy, Debug)]
pub struct Labels<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::label`, over this client's store.
    pub fn label(&self) -> Labels<'_> {
        Labels(self)
    }
}

impl Labels<'_> {
    /// `crate::label::carried`.
    pub async fn carried(&self, id: LabelId) -> Result<Carried, Refusal> {
        self.0
            .on_runtime(async move |client| crate::label::carried(client.store(), id).await)
            .await
    }

    /// `crate::label::rename`.
    pub async fn rename(&self, id: LabelId, name: String, now: Timestamp) -> Result<(), Refusal> {
        self.0
            .on_runtime(async move |client| {
                let accounts = client.shared_mail().roster().await.map_err(|e| {
                    Refusal::Folder(mail_domain::folder::Refusal::Store(e.to_string()))
                })?;
                crate::label::rename(client.store(), &accounts, id, &name, now).await
            })
            .await
    }

    /// `crate::label::delete`.
    pub async fn delete(&self, id: LabelId, now: Timestamp) -> Result<(), Refusal> {
        self.0
            .on_runtime(async move |client| crate::label::delete(client.store(), id, now).await)
            .await
    }
}
