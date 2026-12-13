//! What the client calls in `crate::export`, over its store (file `export_more`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::export::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_store::*;

impl super::export::Export<'_> {
    /// `crate::export::raw_message`.
    pub async fn raw_message(&self, id: MessageId) -> Result<Option<Vec<u8>>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::export::raw_message(client.store(), id)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
