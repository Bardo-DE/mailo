//! What the client calls in `crate::signature`, over its store (file `signature`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::client::Client;
use crate::signature::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_store::*;

/// What the client calls in `crate::signature`.
#[derive(Clone, Copy, Debug)]
pub struct SignatureCalls<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::signature`, over this client's store.
    pub fn signing(&self) -> SignatureCalls<'_> {
        SignatureCalls(self)
    }
}

impl SignatureCalls<'_> {
    /// `crate::signature::of_identity`.
    pub async fn of_identity(&self, identity: IdentityId) -> Result<Vec<Signature>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::signature::of_identity(client.store(), identity)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::signature::default_for`.
    pub async fn default_for(
        &self,
        identity: IdentityId,
        purpose: SignatureUse,
    ) -> Result<Option<Signature>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                crate::signature::default_for(&mut read, identity, purpose)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::signature::restore`.
    pub async fn restore(&self, had: &Signature) -> Result<(), CallError> {
        let had = had.clone();
        self.0
            .on_runtime(async move |client| {
                crate::signature::restore(client.store(), &had)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
