//! What the system says of how windows should look: dark or light, less motion, more contrast.
//!
//! On Linux the desktop portal says it, on macOS the person's own defaults. A system with
//! neither, or whose portal does not answer, says nothing, and the window keeps the defaults.

#[cfg_attr(target_os = "linux", path = "preferences/portal.rs")]
#[cfg_attr(target_os = "macos", path = "preferences/defaults.rs")]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    path = "preferences/unsaid.rs"
)]
mod system;

/// How the system would have windows look. The default is one that prefers nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Preferences {
    pub scheme: Scheme,
    pub motion: Motion,
    pub contrast: Contrast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scheme {
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Motion {
    #[default]
    Full,
    Reduced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Contrast {
    #[default]
    Normal,
    High,
}

/// Tell `told` the system's preferences as they are, and again each time they change, for as long
/// as this is polled. Ends when the system has nothing more to say. Runs on a tokio runtime.
pub async fn follow(told: impl FnMut(Preferences)) {
    system::follow(told).await;
}
