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
        crate::history::record(self.0.store(), thread, now).await
    }
}
