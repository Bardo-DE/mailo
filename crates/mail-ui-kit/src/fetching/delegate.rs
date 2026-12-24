//! Who schedules fetching, as the window asks it.
//!
//! Where a `mailo watch` runs it is the session's sync engine, and the window leaves scheduled
//! fetching to it and keeps the requests a person makes (`mail_core::client::schedule::Schedule` has
//! the rule and why). Asking whether one runs is the window's: [`Delegate`].
//!
//! The mail the watch stores is not the window's doing: the client hears that another process has
//! committed (`mail_store::Store::hear_others`) and reads again.

use mail_core::client::ipc::Environment;
use mail_core::client::profile::ProfileId;
use mail_core::client::schedule::Schedule;
use std::sync::Arc;

/// The watch's lock a window asks about: its Profile's, as the program that opened it says.
#[derive(Debug, Clone)]
pub struct WatchLock {
    /// Whose mail the program is over.
    pub profile: ProfileId,
    /// What the program was started with, which says where the watch's lock is.
    pub environment: Environment,
    /// Whether the program's own watch, in this process, holds the lock: mailo.app's.
    pub watching_here: fn() -> bool,
}

impl WatchLock {
    /// Whether a watch holds the lock now: this process's own, asked first, or another's
    /// ([`mail_core::client::ipc::watching::running`]). Asked every time: a watch may start or
    /// stop while the window is open.
    pub fn held(&self) -> bool {
        (self.watching_here)()
            || mail_core::client::ipc::watching::running(&self.profile, &self.environment)
    }
}

/// What reports who schedules, as a root context. The launched window is given
/// [`Delegate::server`]; a window given none schedules for itself, as a test's does, so that the
/// person's real watch, if there is one, does not change what a test sees.
#[derive(Clone)]
pub struct Delegate(pub Arc<dyn Fn() -> Schedule + Send + Sync>);

impl Delegate {
    /// Asks `lock`, every time it is asked.
    pub fn server(lock: WatchLock) -> Self {
        Self(Arc::new(move || {
            if lock.held() {
                Schedule::Watch
            } else {
                Schedule::Window
            }
        }))
    }
}

impl Default for Delegate {
    fn default() -> Self {
        Self(Arc::new(|| Schedule::Window))
    }
}

impl std::fmt::Debug for Delegate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Delegate(..)")
    }
}
