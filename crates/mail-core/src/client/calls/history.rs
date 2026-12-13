//! What the client calls in `crate::history`, over its store (file `history`).

use crate::client::Client;
use jiff::Timestamp;
use mail_domain::*;

/// What the client calls in `crate::history`.
#[derive(Clone, Copy, Debug)]
pub struct History<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::history`, over this client's store.
    pub fn history(&self) -> History<'_> {
        History(self)
    }
}

impl History<'_> {
    /// `crate::history::record`.
    pub async fn record(&self, thread: ThreadId, now: Timestamp) {
        self.0
            .on_runtime(async move |client| {
                crate::history::record(client.store(), thread, now).await
            })
            .await
    }
}
