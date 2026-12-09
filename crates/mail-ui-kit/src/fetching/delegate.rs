//! Who schedules fetching, as the window asks it.
//!
//! Where a `mailo watch` runs it is the session's sync engine, and the window leaves scheduled
//! fetching to it and keeps the requests a person makes (`mail_core::client::schedule::Schedule` has
//! the rule and why). Asking whether one runs is the window's: [`Delegate`].
//!
//! The mail the watch stores is not the window's doing: [`super::external`] tells the window that
//! something it did not write has landed.

use mail_core::client::schedule::Schedule;
use std::sync::Arc;

/// What reports who schedules. The real one unless a test provided its own, as
/// [`super::Passer`] is.
#[derive(Clone)]
pub struct Delegate(pub Arc<dyn Fn() -> Schedule + Send + Sync>);

impl Delegate {
    /// Asks the watch's lock for this Profile ([`mail_core::client::ipc::watching::running`]), every
    /// time it is asked: a watch may start or stop while the window is open. mailo.app's own
    /// watch, in this process, is asked first (`Program::resident`).
    #[cfg(not(any(test, feature = "testing")))]
    pub fn server() -> Self {
        Self(Arc::new(|| {
            if crate::program::watching_here()
                || mail_core::client::ipc::watching::running(
                    &crate::program::profile(),
                    &crate::program::environment(),
                )
            {
                Schedule::Watch
            } else {
                Schedule::Window
            }
        }))
    }

    /// Not in a test: the person's real watch, if there is one, must not change what a test sees.
    #[cfg(any(test, feature = "testing"))]
    pub fn server() -> Self {
        Self(Arc::new(|| Schedule::Window))
    }
}

impl std::fmt::Debug for Delegate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Delegate(..)")
    }
}
