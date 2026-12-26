//! Waiting between passes: parked in IDLE, or asleep for a poll interval.
//!
//! What the outbox has due is not waited for here: the scheduler asks for a pass when a send comes
//! due ([`crate::schedule`]), whatever the account's connection is doing.

use super::{ImapEngine, Notify};
use crate::runtime::RuntimeError;
use crate::runtime::{IDLE_REARM, Woke};
use mail_domain::{MailboxRef, WatchMode};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Why a held IDLE was ended from this side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// It was held for [`IDLE_REARM`].
    Rearm,
    /// The caller asked the wait to stop.
    Cancelled,
}

impl ImapEngine {
    /// Wait for new mail, the way the server prefers.
    ///
    /// IDLE where the server offers it, held for at most [`IDLE_REARM`]; `poll` otherwise, and
    /// after an IDLE the server ended without news. A held IDLE that is due to be issued again is
    /// ended in protocol (`DONE` rather than a dropped socket), through the same path as
    /// cancellation. Reads the engine's clock, as a watch must: it outlives any `now` it could be
    /// handed.
    pub async fn wait(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        poll: Duration,
    ) -> Result<Woke, RuntimeError> {
        let clock = self.clock.clone();
        let learning = self.notifies() == Notify::Unasked;

        // An account that keeps its mail here has no server to park in IDLE on, whatever its
        // stored capabilities say: it only ever sleeps.
        let server = self.courier.plan.incoming.caps().has_server;
        if server && matches!(self.caps().watch, WatchMode::Idle) {
            // IDLE is not held for ever: past `IDLE_REARM` it is ended in protocol and the wait
            // returns, so the next one issues it again on a fresh connection, and the pass in
            // between proves the account is reachable rather than assuming it.
            let rearm = clock.sleep(IDLE_REARM);
            let inner = cancel.child_token();
            // Scoped, so the watch lets go of the engine before the arms below read it.
            let (ended, result) = {
                let watched = self.watch(mailbox, &inner);
                tokio::pin!(watched, rearm);
                let mut ended = None;
                let result = loop {
                    tokio::select! {
                        result = &mut watched => break result,
                        () = &mut rearm, if ended.is_none() => {
                            ended = Some(Ended::Rearm);
                            inner.cancel();
                        }
                        () = cancel.cancelled(), if ended.is_none() => {
                            ended = Some(Ended::Cancelled);
                            inner.cancel();
                        }
                    }
                };
                (ended, result)
            };
            match (ended, result) {
                // Held as long as IDLE should be, and ended for it: a look at the account, as a
                // JMAP stream that reaches its hold is. No floor: this is not a busy mailbox.
                (Some(Ended::Rearm), Ok(_) | Err(RuntimeError::Cancelled)) => {
                    return Ok(Woke::Interval);
                }
                (Some(Ended::Cancelled), Ok(_)) => return Err(RuntimeError::Cancelled),
                (_, Err(e)) => return Err(e),
                (None, Ok(true)) => return Ok(Woke::Mail),
                // The server has no `NOTIFY`, which this watch has just found out: the caller
                // watches the other mailboxes itself, and is told to begin now rather than after
                // an interval.
                (None, Ok(false)) if learning && self.notifies() == Notify::Absent => {
                    return Ok(Woke::Interval);
                }
                // IDLE ended without news: the poll interval below is the floor.
                (None, Ok(false)) => {}
            }
        }

        tokio::select! {
            () = clock.sleep(poll) => Ok(Woke::Interval),
            () = cancel.cancelled() => Err(RuntimeError::Cancelled),
        }
    }
}
