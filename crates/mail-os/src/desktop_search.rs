//! The desktop's search of mail: the recent conversations and the people in the address book,
//! handed to `org.bardo.Intents1.Index` so the desktop's launcher finds them as the person types
//! without starting mail.
//!
//! The router answers the launcher's searches from an index the apps push to. The window keeps
//! mail's part of it ([`start`]). Only where there is a session bus: macOS and Windows have no
//! router, and there nothing is pushed.

use mail_core::Store;
use std::sync::Arc;

mod entry;
#[cfg(not(any(target_os = "macos", windows)))]
mod push;

pub use entry::{IndexBatch, IndexEntry, SpaceScope, kind_of};

/// The router's bus name: whose index this is, and the only caller mailo's intent provider
/// answers.
pub const ROUTER: &str = "org.bardo.Intents1";

/// Keep the router's index of `store` for as long as the process runs: the window's, once its
/// store is open. Returns at once; a session bus that cannot be reached is a debug line.
pub fn start(store: Arc<Store>) {
    #[cfg(not(any(target_os = "macos", windows)))]
    push::start(store);
    #[cfg(any(target_os = "macos", windows))]
    drop(store);
}
