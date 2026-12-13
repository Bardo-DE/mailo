//! What the client calls in `crate::snooze`, over its store (file `snooze`).

use crate::client::CallError;
use crate::client::Client;
use jiff::Timestamp;
use mail_domain::*;

/// What the client calls in `crate::snooze`.
#[derive(Clone, Copy, Debug)]
pub struct Snooze<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::snooze`, over this client's store.
    pub fn snooze(&self) -> Snooze<'_> {
        Snooze(self)
    }
}

impl Snooze<'_> {
    /// `crate::snooze::pin`.
    pub async fn pin(&self, thread: ThreadId, now: Timestamp) -> Result<bool, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::snooze::pin(client.store(), thread, now)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
