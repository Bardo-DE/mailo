//! What the client calls in `crate::receipt`, over its store (file `receipt`).

use crate::client::CallError;
use crate::client::Client;
use crate::receipt::*;
use jiff::Timestamp;
use mail_domain::*;

/// What the client calls in `crate::receipt`.
#[derive(Clone, Copy, Debug)]
pub struct Receipt<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::receipt`, over this client's store.
    pub fn receipt(&self) -> Receipt<'_> {
        Receipt(self)
    }
}

impl Receipt<'_> {
    /// `crate::receipt::answer`.
    pub async fn answer(
        &self,
        message: MessageId,
        answer: ReceiptAnswer,
        now: Timestamp,
    ) -> Result<Settled, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let settled = crate::receipt::answer(&mut write, message, answer, now).await?;
                write.commit().await?;
                Ok(settled)
            })
            .await
    }
}
