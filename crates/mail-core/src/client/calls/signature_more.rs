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
use mail_store::*;

impl super::signature::SignatureCalls<'_> {
    /// `crate::signature::every`.
    pub async fn every(&self) -> Result<Vec<(Identity, Vec<Signature>)>, CallError> {
        let mut read = self.0.store().read().await?;
        crate::signature::every(&mut read)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::signature::create`.
    pub async fn create(&self, identity: IdentityId, name: &str) -> Result<Signature, CallError> {
        crate::signature::create(self.0.store(), identity, name)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::signature::write`.
    pub async fn write(&self, id: SignatureId, doc: &Doc) -> Result<Signature, CallError> {
        crate::signature::write(self.0.store(), id, doc)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::signature::rename`.
    pub async fn rename(&self, id: SignatureId, name: &str) -> Result<Signature, CallError> {
        crate::signature::rename(self.0.store(), id, name)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::signature::make_default`.
    pub async fn make_default(
        &self,
        id: SignatureId,
        purpose: SignatureUse,
        default: IsDefault,
    ) -> Result<Signature, CallError> {
        crate::signature::make_default(self.0.store(), id, purpose, default)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::signature::delete`.
    pub async fn delete(&self, id: SignatureId) -> Result<Signature, CallError> {
        crate::signature::delete(self.0.store(), id)
            .await
            .map_err(crate::client::CallError::from)
    }
}
