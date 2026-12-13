//! What the client calls in `crate::rules`, over its store (file `rules_manage_more`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::rules::manage::*;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_logic::rules::manage::Sending;
use mail_store::*;

impl super::rules_manage::RulesManage<'_> {
    /// `crate::rules::manage::templates`.
    pub async fn templates(&self, account: AccountId) -> Vec<String> {
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::templates(client.store(), account).await
            })
            .await
    }

    /// `crate::rules::manage::apply_to`.
    pub async fn apply_to(
        &self,
        threads: &[mail_domain::ThreadId],
        sending: Sending,
        now: Timestamp,
    ) -> Result<usize, CallError> {
        let threads = threads.to_vec();
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::apply_to(client.store(), &threads, sending, now)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::manage::would_send`.
    pub async fn would_send(&self, threads: &[mail_domain::ThreadId]) -> bool {
        let threads = threads.to_vec();
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::would_send(client.store(), &threads).await
            })
            .await
    }
}
