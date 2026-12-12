//! What the client calls in `crate::compose`, over its store (file `compose_weight`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::compose::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::compose::weight::{SendLimit, Weight};
use mail_logic::editor::Doc;
use mail_store::*;

impl super::compose::Compose<'_> {
    /// `crate::compose::send_limit`.
    pub async fn send_limit(&self, account: &AccountId) -> SendLimit {
        crate::compose::send_limit(self.0.store(), account).await
    }

    /// `crate::compose::can_ask_delivery_report`.
    pub async fn can_ask_delivery_report(&self, account: &AccountId) -> bool {
        crate::compose::can_ask_delivery_report(self.0.store(), account).await
    }

    /// `crate::compose::weigh`.
    pub async fn weigh(&self, draft: &Draft) -> Weight {
        crate::compose::weigh(self.0.store(), draft).await
    }
}
