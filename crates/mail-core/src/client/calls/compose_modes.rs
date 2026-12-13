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
        let to = to.to_vec();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = crate::compose::redirect(&mut write, message, &to, grace, now).await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }
}
