//! What the client calls in `crate::identity`, over its store (file `identity_more`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::identity::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_store::*;

impl super::identity::IdentityCalls<'_> {
    /// `crate::identity::remove_alias`.
    pub async fn remove_alias(&self, id: IdentityId) -> Result<(), CallError> {
        crate::identity::remove_alias(self.0.store(), id)
            .await
            .map_err(crate::client::CallError::from)
    }
}
