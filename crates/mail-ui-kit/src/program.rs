//! What the running program tells the window of itself, once, as it starts: whose mail it is over
//! and whether its own watch, in this process, holds the lock. Fetching asks both to know who
//! schedules it.

use mail_core::client::profile::ProfileId;
use std::sync::OnceLock;

static PROFILE: OnceLock<ProfileId> = OnceLock::new();
static ENVIRONMENT: OnceLock<mail_core::client::ipc::Environment> = OnceLock::new();
static WATCHING_HERE: OnceLock<fn() -> bool> = OnceLock::new();

/// Record the program's Profile, what it was started with and whether it watches in this process.
/// The first call wins.
pub fn record(
    profile: ProfileId,
    environment: mail_core::client::ipc::Environment,
    watching_here: fn() -> bool,
) {
    #[expect(clippy::let_underscore_must_use, reason = "the first call wins")]
    let _ = PROFILE.set(profile);
    #[expect(clippy::let_underscore_must_use, reason = "the first call wins")]
    let _ = ENVIRONMENT.set(environment);
    #[expect(clippy::let_underscore_must_use, reason = "the first call wins")]
    let _ = WATCHING_HERE.set(watching_here);
}

/// Whose mail the running program is over: the default Profile's until [`record`] is called.
pub fn profile() -> ProfileId {
    PROFILE
        .get()
        .cloned()
        .unwrap_or_else(|| mail_core::client::profile::Profile::default().id().clone())
}

/// What the running program was started with: empty until [`record`] is called.
pub fn environment() -> mail_core::client::ipc::Environment {
    ENVIRONMENT.get().cloned().unwrap_or_default()
}

/// Whether the program's own watch, in this process, holds the lock: a window of this process asks
/// it before it knocks on the lock's door.
pub fn watching_here() -> bool {
    WATCHING_HERE.get().is_some_and(|here| here())
}
