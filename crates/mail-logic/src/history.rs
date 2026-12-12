//! How long History keeps what was opened.

use jiff::{SignedDuration, Timestamp};

/// How long a conversation stays in History after it was last opened. Recording an open forgets
/// whatever is older, so nothing else has to sweep.
pub const KEPT: SignedDuration = SignedDuration::from_hours(24 * 90);

/// The instant before which an open recorded at `at` forgets the rest.
pub fn cutoff(at: Timestamp) -> Timestamp {
    at - KEPT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_open_forgets_what_was_opened_ninety_days_before_it() {
        let at = Timestamp::from_second(1_800_000_000).unwrap();
        assert_eq!(KEPT, SignedDuration::from_hours(24 * 90));
        assert_eq!(at.as_second() - cutoff(at).as_second(), 90 * 86_400);
    }
}
