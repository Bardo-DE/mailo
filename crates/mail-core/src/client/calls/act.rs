//! What the client calls in `crate::act`, over its store (file `act`).

use crate::client::Client;
use mail_domain::*;
use mail_logic::undo::Undo;

/// What the client calls in `crate::act`.
#[derive(Clone, Copy, Debug)]
pub struct Act<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::act`, over this client's store.
    pub fn acting(&self) -> Act<'_> {
        Act(self)
    }
}

impl Act<'_> {
    /// `crate::act::perform`.
    pub async fn perform(&self, thread: ThreadId, op: Op) -> Option<Undo> {
        self.0
            .on_runtime(async move |client| crate::act::perform(client.store(), thread, op).await)
            .await
    }

    /// `crate::act::take_back`.
    pub async fn take_back(&self, entry: &Undo) -> bool {
        let entry = entry.clone();
        self.0
            .on_runtime(async move |client| crate::act::take_back(client.store(), &entry).await)
            .await
    }
}
