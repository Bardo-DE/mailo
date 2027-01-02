//! What the client calls in `crate::phishing`, over its store (file `phishing`).

use crate::client::CallError;
use crate::client::Client;
use mail_domain::{MessageId, ThreadId};
use mail_logic::trust::warnings::Known;
use mail_logic::undo::Undo;

/// What the client calls in `crate::phishing`.
#[derive(Clone, Copy, Debug)]
pub struct Phishing<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::phishing`, over this client's store.
    pub fn phishing(&self) -> Phishing<'_> {
        Phishing(self)
    }
}

impl Phishing<'_> {
    /// `crate::phishing::report`.
    pub async fn report(&self, thread: ThreadId) -> Result<Vec<Undo>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::phishing::report(client.store(), thread)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// `crate::phishing::withdraw`.
    pub async fn withdraw(&self, thread: ThreadId) -> Result<Vec<Undo>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::phishing::withdraw(client.store(), thread)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// `crate::phishing::reported`.
    pub async fn reported(&self, ids: &[MessageId]) -> Result<Vec<MessageId>, CallError> {
        let ids = ids.to_vec();
        self.0
            .on_runtime(async move |client| {
                crate::phishing::reported(client.store(), &ids)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// `crate::phishing::known`.
    pub async fn known(&self) -> Result<Known, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                crate::phishing::known(&mut read)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }
}
