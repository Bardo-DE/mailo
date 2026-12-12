//! What the client calls in `crate::follow`, over its store (file `follow_up`).

use crate::client::CallError;
use crate::client::Client;
use crate::follow_up::*;
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::notify::Notifier;

/// What the client calls in `crate::follow_up`.
#[derive(Clone, Copy, Debug)]
pub struct FollowUp<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::follow_up`, over this client's store.
    pub fn follow_up(&self) -> FollowUp<'_> {
        FollowUp(self)
    }
}

impl FollowUp<'_> {
    /// `crate::follow_up::after_queue`.
    pub async fn after_queue(
        &self,
        draft: &Draft,
        raw: &[u8],
        at: Option<Timestamp>,
        set: Timestamp,
    ) -> Result<(), CallError> {
        crate::follow_up::after_queue(self.0.store(), draft, raw, at, set)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::follow_up::next_due`.
    pub async fn next_due(&self) -> Option<Timestamp> {
        crate::follow_up::next_due(self.0.store()).await
    }

    /// `crate::follow_up::sweep_and_announce`.
    pub async fn sweep_and_announce(
        &self,
        notifier: Option<&dyn Notifier>,
        now: Timestamp,
    ) -> Result<Swept, CallError> {
        crate::follow_up::sweep_and_announce(self.0.store(), notifier, now)
            .await
            .map_err(crate::client::CallError::from)
    }
}
