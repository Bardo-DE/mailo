//! A connection kept from one exchange for the next.

use crate::net::{Transport, within};
use jiff::{SignedDuration, Timestamp};
use mail_proto::IoNeed;
use std::time::Duration;

/// How long a kept connection waits for the next exchange before a new one is opened instead.
///
/// Long enough for what the store does between the steps of a pass, and far short of what a
/// server lets a quiet connection sit: thirty minutes for IMAP (RFC 9051 §5.4), five for SMTP
/// between commands (RFC 5321 §4.5.3.2.7). A NAT that forgets a quiet mapping sooner leaves a
/// socket that only [`NetError::Stalled`](crate::net::NetError::Stalled) would end, minutes later; a minute is not that.
const KEPT_FOR: SignedDuration = SignedDuration::from_secs(60);

/// How long a server has to answer the `QUIT` or `LOGOUT` that ends a connection.
const SAYING_GOODBYE: Duration = Duration::from_secs(5);

/// A connection kept from one exchange for the next.
#[derive(Debug)]
pub(crate) struct Line {
    pub transport: Transport,
    /// When the last exchange on it finished, or it was opened.
    pub since: Timestamp,
    /// Whether a session has read its greeting and signed in.
    pub greeted: bool,
}

impl Line {
    /// Whether it has waited no longer than [`KEPT_FOR`].
    pub fn fresh(&self, now: Timestamp) -> bool {
        now.duration_since(self.since) < KEPT_FOR
    }

    /// Say `farewell` and close it, whatever the server answers, or nothing: all that was asked
    /// on it has been answered, and nothing said now can change that.
    pub async fn close(mut self, farewell: Vec<u8>) {
        let goodbye = async {
            self.transport.satisfy(&IoNeed::Write(farewell)).await?;
            self.transport.satisfy(&IoNeed::Read).await
        };
        if let Err(e) = within(SAYING_GOODBYE, "saying goodbye", goodbye).await {
            log::debug!("a connection closed without its goodbye: {e}");
        }
    }
}
