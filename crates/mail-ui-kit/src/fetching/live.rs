//! Push in the window: how the window holds a connection to hear the server.
//!
//! The scheduler (`mail_core::client::schedule`) decides which accounts are watched, turns what the
//! watch hears into the events the link reads, and reconnects when the connection is lost; what
//! it is lent is [`Listener`], the one place the window reaches a server to wait on it and the
//! lock that says whether anyone else already does. The launched window is given the real ones; a
//! test provides its own.

use super::delegate::WatchLock;
use mail_core::client::Client;
use mail_core::client::fetch::RETRY_NOW;
use mail_core::client::fetch::{Listen, Pushers};
use mail_core::client::schedule::{Daemon, Lost};
use std::sync::Arc;
use std::time::Duration;

/// What the watch is, and what it asks of its surroundings, as a root context. The launched
/// window is given [`Listener::server`]; a window given none watches no account and reaches no
/// server, as [`Listener::default`] says.
#[derive(Clone)]
pub struct Listener {
    pub listen: Listen,
    /// Every account that can be pushed to, as the store describes them now.
    pub pushers: Pushers,
    pub daemon: Arc<dyn Fn() -> Daemon + Send + Sync>,
    /// How long after being wanted a watch connects, so that opening a window is not also a
    /// second connection racing the first pass.
    pub first: Duration,
    /// How soon after the window opens the accounts already known are first fetched.
    pub beat: Duration,
    /// The floor under the wait between one lost connection and the next attempt.
    pub retry: Duration,
}

impl Listener {
    /// The servers, through [`mail_core::client::SyncOps::listen`]; the watch, through
    /// `lock`.
    pub fn server(client: &Client, lock: WatchLock) -> Self {
        Self {
            listen: client.net().listen(),
            pushers: mail_core::client::fetch::pushers(),
            daemon: Arc::new(move || {
                // Racy by nature, as the lock's own documentation says: a watch that starts a
                // moment later is noticed the next time a link rests or the accounts change.
                // A `mailo watch`, or mailo.app's own, is the one that holds the connection, and
                // the window leaves scheduled fetching to it (`super::delegate`).
                if lock.held() {
                    Daemon::Holding
                } else {
                    Daemon::Absent
                }
            }),
            first: Duration::from_secs(4),
            beat: mail_logic::schedule::BEAT,
            retry: RETRY_NOW,
        }
    }
}

/// No account is pushed to, so none is watched, and nothing is connected to.
impl Default for Listener {
    fn default() -> Self {
        Self {
            listen: Arc::new(|_, _, _, _, _| {
                Box::pin(async {
                    Err(Lost {
                        retry: mail_domain::Retry::Fatal,
                        why: String::new(),
                    })
                })
            }),
            pushers: Arc::new(|_, _| Box::pin(std::future::ready(Vec::new()))),
            daemon: Arc::new(|| Daemon::Absent),
            first: Duration::ZERO,
            beat: mail_logic::schedule::BEAT,
            retry: RETRY_NOW,
        }
    }
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Listener(..)")
    }
}
