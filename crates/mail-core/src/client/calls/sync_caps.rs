//! What the client calls in `crate::sync`, over its store (file `sync_caps`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::sync::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_store::*;

impl super::sync::Sync<'_> {
    /// `crate::sync::caps_of`.
    pub async fn caps_of(&self, account: AccountId) -> Option<AccountCaps> {
        self.0
            .on_runtime(async move |client| crate::sync::caps_of(client.store(), account).await)
            .await
    }
}
