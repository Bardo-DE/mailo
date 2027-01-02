//! What the client calls in `crate::rules`, over its store (file `rules_block`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::client::Client;
use crate::rules::block::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_logic::rules::block::Blocked;
use mail_store::*;

/// What the client calls in `crate::rules::block`.
#[derive(Clone, Copy, Debug)]
pub struct RulesBlockCalls<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::rules::block`, over this client's store.
    pub fn blocking(&self) -> RulesBlockCalls<'_> {
        RulesBlockCalls(self)
    }
}

impl RulesBlockCalls<'_> {
    /// `crate::rules::block::who_to_block`.
    pub async fn who_to_block(
        &self,
        thread: ThreadId,
    ) -> Result<Option<mail_domain::EmailAddress>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::rules::block::who_to_block(client.store(), thread)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::block::domain_to_block`.
    pub async fn domain_to_block(
        &self,
        email: &EmailAddress,
    ) -> Result<Option<SenderPattern>, CallError> {
        let email = email.clone();
        self.0
            .on_runtime(async move |client| {
                crate::rules::block::domain_to_block(client.store(), &email)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::block::block`.
    pub async fn block(&self, sender: &SenderPattern) -> Result<Blocked, CallError> {
        let sender = sender.clone();
        self.0
            .on_runtime(async move |client| {
                crate::rules::block::block(client.store(), &sender)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::block::withdraw`.
    pub async fn withdraw(&self, sender: &SenderPattern) -> Result<(), CallError> {
        let sender = sender.clone();
        self.0
            .on_runtime(async move |client| {
                crate::rules::block::withdraw(client.store(), &sender)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::block::unblock`.
    pub async fn unblock(&self, sender: &SenderPattern) -> Result<Unblocked, CallError> {
        let sender = sender.clone();
        self.0
            .on_runtime(async move |client| {
                crate::rules::block::unblock(client.store(), &sender)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::block::listed`.
    pub async fn listed(&self) -> Result<Vec<Listed>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::rules::block::listed(client.store())
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
