//! What the client calls in `crate::snooze`, over its store (file `snooze`).

use crate::client::CallError;
use crate::client::Client;
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::notify::{Notifier, Whom};
use std::sync::Arc;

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
    /// `crate::snooze::announce_back`.
    pub async fn announce_back(
        &self,
        notifier: Option<Arc<dyn Notifier>>,
        whom: Whom,
        now: Timestamp,
    ) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::snooze::announce_back(client.store(), notifier.as_deref(), whom, now)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::not_sent::announce`.
    pub async fn announce_not_sent(
        &self,
        notifier: Option<Arc<dyn Notifier>>,
    ) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::not_sent::announce(client.store(), notifier.as_deref())
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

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
