//! What the client calls in `crate::history`, over its store (file `history`).

use crate::client::{CallError, Client};
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::history::Opened;
use mail_logic::scope::Scope;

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

    /// `crate::history::forget`.
    pub async fn forget(&self, thread: ThreadId) -> Result<Option<Opened>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::history::forget(client.store(), thread)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// `crate::history::put_back`.
    pub async fn put_back(&self, opened: Opened) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::history::put_back(client.store(), opened)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// `crate::history::clear`.
    pub async fn clear(&self, scope: Scope, now: Timestamp) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::history::clear(client.store(), &scope.over(Filter::All), now)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }
}
