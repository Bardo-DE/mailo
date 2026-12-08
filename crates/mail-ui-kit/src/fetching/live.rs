//! Push in the window: how the window holds a connection to hear the server.
//!
//! The scheduler (`mail_client::schedule`) decides which accounts are watched, turns what the
//! watch hears into the events the link reads, and reconnects when the connection is lost; what
//! it is lent is [`Listener`], the one place the window reaches a server to wait on it and the
//! lock that says whether anyone else already does. A test provides its own.

use mail_client::Client;
use mail_client::fetch::RETRY_NOW;
use mail_client::fetch::{Listen, Pushers};
use mail_client::schedule::Daemon;
#[cfg(any(test, feature = "testing"))]
use mail_client::schedule::Lost;
use std::sync::Arc;
use std::time::Duration;

/// What the watch is, and what it asks of its surroundings. The real ones unless a test
/// provided its own, as [`super::Passer`] is.
#[derive(Clone)]
pub struct Listener {
    pub listen: Listen,
    /// Every account that can be pushed to, as the store describes them now.
    pub pushers: Pushers,
    pub daemon: Arc<dyn Fn() -> Daemon + Send + Sync>,
    /// How long after being wanted a watch connects, so that opening a window is not also a
    /// second connection racing the first pass.
    pub first: Duration,
    /// The floor under the wait between one lost connection and the next attempt.
    pub retry: Duration,
}

impl Listener {
    /// The servers, through [`mail_client::SyncOps::listen`]; the daemon, through its lock.
    #[cfg(not(any(test, feature = "testing")))]
    pub fn server(client: &Client) -> Self {
        Self {
            listen: client.net().listen(),
            pushers: mail_client::fetch::pushers(),
            daemon: Arc::new(|| {
                // Racy by nature, as the lock's own documentation says: a daemon that starts a
                // moment later is noticed the next time a link rests or the accounts change.
                match mail_client::ipc::agent(&crate::program::environment()) {
                    Ok(agent) if agent.is_running() => Daemon::Holding,
                    // A `mailo watch`, or mailo.app's own (`Program::resident`), is the one
                    // that holds the connection, and the window leaves scheduled fetching to it
                    // (`super::delegate`).
                    _ if crate::program::watching_here()
                        || mail_client::ipc::watching::running(
                            &crate::program::profile(),
                            &crate::program::environment(),
                        ) =>
                    {
                        Daemon::Holding
                    }
                    _ => Daemon::Absent,
                }
            }),
            first: Duration::from_secs(4),
            retry: RETRY_NOW,
        }
    }

    /// Not in a test: a watch opens sockets, and a test that forgot to provide its own must not
    /// reach one. No account is pushed to, so none is watched.
    #[cfg(any(test, feature = "testing"))]
    pub fn server(_: &Client) -> Self {
        Self {
            listen: Arc::new(|_, _, _, _, _| {
                Err(Lost {
                    retry: mail_domain::Retry::Fatal(
                        "a test watched without providing a Listener".to_owned(),
                    ),
                    why: "a test watched without providing a Listener".to_owned(),
                })
            }),
            pushers: Arc::new(|_, _| Vec::new()),
            daemon: Arc::new(|| Daemon::Absent),
            first: Duration::ZERO,
            retry: RETRY_NOW,
        }
    }
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Listener(..)")
    }
}
