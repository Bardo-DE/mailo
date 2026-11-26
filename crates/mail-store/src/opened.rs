//! How long History is kept, shared by both stores so they cannot disagree.

use jiff::{SignedDuration, Timestamp};

/// How long a conversation stays in History after it was last opened. Recording an open forgets
/// whatever is older, so nothing else has to sweep.
pub const OPENED_KEPT: SignedDuration = SignedDuration::from_hours(24 * 90);

/// The instant before which an open recorded at `at` forgets the rest.
pub(crate) fn cutoff(at: Timestamp) -> Timestamp {
    at - OPENED_KEPT
}
