//! What the client calls in `crate::erase`, over its store (file `erase`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::client::Client;
use crate::erase::*;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_logic::erase::Policy;
use mail_store::*;

/// What the client calls in `crate::erase`.
#[derive(Clone, Copy, Debug)]
pub struct EraseCalls<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::erase`, over this client's store.
    pub fn erasing(&self) -> EraseCalls<'_> {
        EraseCalls(self)
    }
}

impl EraseCalls<'_> {
    /// `crate::erase::sweep`.
    pub async fn sweep(&self, policy: &Policy, now: Timestamp) -> Vec<MessageId> {
        if policy.idle() {
            return Vec::new();
        }
        let accounts = crate::Logged::or_log_default(
            self.0.net().roster(),
            "the accounts could not be read",
        );
        crate::erase::sweep(self.0.store(), &accounts, policy, now).await
    }
}
