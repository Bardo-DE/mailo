//! What the client calls in `crate::compose`, over its store (file `compose_modes`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::compose::*;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::compose::Redirected;
use mail_logic::editor::Doc;
use mail_store::*;

impl super::compose::Compose<'_> {
    /// `crate::compose::redirect`.
    pub async fn redirect(
        &self,
        message: MessageId,
        to: &[Address],
        grace: jiff::SignedDuration,
        now: Timestamp,
    ) -> Result<Redirected, CallError> {
        self.write(async |write| {
            crate::compose::redirect(write, message, to, grace, now).await
        })
        .await
    }
}
