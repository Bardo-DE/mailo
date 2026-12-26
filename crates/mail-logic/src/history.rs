//! What History holds, and how long it keeps what was opened.

use jiff::{SignedDuration, Timestamp};
use mail_domain::ThreadId;

/// A conversation in History and when it was last opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opened {
    pub thread: ThreadId,
    pub at: Timestamp,
}

/// How long a conversation stays in History after it was last opened. Recording an open forgets
/// whatever is older, so nothing else has to sweep.
pub const KEPT: SignedDuration = SignedDuration::from_hours(24 * 90);

/// The instant before which an open recorded at `at` forgets the rest.
pub fn cutoff(at: Timestamp) -> Timestamp {
    at - KEPT
}
