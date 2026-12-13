//! What the client calls in `crate::graph`, over its store (file `graph_push`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::client::Client;
use crate::error::Logged;
use crate::sync::graph_push::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_store::*;

/// What the client calls in `crate::sync::graph_push`.
#[derive(Clone, Copy, Debug)]
pub struct GraphPushCalls<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::sync::graph_push`, over this client's store.
    pub fn graph_pushing(&self) -> GraphPushCalls<'_> {
        GraphPushCalls(self)
    }
}

impl GraphPushCalls<'_> {
    /// `crate::sync::graph_push::relay`.
    pub async fn relay(&self, account: AccountId) -> Option<String> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client
                    .store()
                    .read()
                    .await
                    .or_log("the store could not be read for the push relay")?;
                crate::sync::graph_push::relay(&mut read, &account).await
            })
            .await
    }

    /// `crate::sync::graph_push::set_relay`.
    pub async fn set_relay(
        &self,
        account: AccountId,
        text: &str,
    ) -> Result<Option<String>, CallError> {
        let text = text.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::sync::graph_push::set_relay(client.store(), account, &text)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::sync::graph_push::relayed`.
    pub async fn relayed(&self, account: Configured) -> bool {
        self.0
            .on_runtime(async move |client| {
                let Some(mut read) = client
                    .store()
                    .read()
                    .await
                    .or_log("the store could not be read for the push relay")
                else {
                    return false;
                };
                crate::sync::graph_push::relayed(&mut read, &account).await
            })
            .await
    }
}
