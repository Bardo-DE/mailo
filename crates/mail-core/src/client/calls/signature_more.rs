//! What the client calls in `crate::signature`, over its store (file `signature_more`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::signature::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_logic::signature::Picture;
use mail_store::*;

impl super::signature::SignatureCalls<'_> {
    /// `crate::signature::every`.
    pub async fn every(&self) -> Result<Vec<(Identity, Vec<Signature>)>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                crate::signature::every(&mut read)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::signature::create`.
    pub async fn create(&self, identity: IdentityId, name: &str) -> Result<Signature, CallError> {
        let name = name.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::signature::create(client.store(), identity, &name)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::signature::write`.
    pub async fn write(
        &self,
        id: SignatureId,
        doc: &Doc,
        added: &[Picture],
    ) -> Result<Signature, CallError> {
        let (doc, added) = (doc.clone(), added.to_vec());
        self.0
            .on_runtime(async move |client| {
                crate::signature::write(client.store(), id, &doc, &added)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::signature::rename`.
    pub async fn rename(&self, id: SignatureId, name: &str) -> Result<Signature, CallError> {
        let name = name.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::signature::rename(client.store(), id, &name)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::signature::make_default`.
    pub async fn make_default(
        &self,
        id: SignatureId,
        purpose: SignatureUse,
        default: IsDefault,
    ) -> Result<Signature, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::signature::make_default(client.store(), id, purpose, default)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::signature::delete`.
    pub async fn delete(&self, id: SignatureId) -> Result<Signature, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::signature::delete(client.store(), id)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
