//! How a failure should be handled. Without this split the outbox backoff loop has nothing
//! to branch on, and "reconnect this account" has no way to reach the UI.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// What to do about a failed operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Retry {
    /// Transient and cheap to retry at once, e.g. a dropped connection mid-command.
    Now,
    /// Retry after a delay. The runtime applies its own backoff on top of this floor.
    After(Duration),
    /// Credentials were rejected or a token was revoked. Retrying cannot help; the user
    /// must reauthenticate. Surfaces in the UI as a per-account banner.
    NeedsReauth,
    /// The desktop's account service no longer lets Mail use the account: the grant was
    /// withdrawn, or never covered this. Signing in again cannot help; the person allows Mail
    /// again, in the service's own consent sheet.
    NeedsGrant,
    /// Permanently failed. The queued operation is dropped and its undo patch applied. What to
    /// tell the person is the failure's own words, kept beside this by whoever holds both.
    Fatal,
    /// Perhaps done: the server was handed it and the connection ended before it answered. The
    /// queued operation is dropped as for [`Retry::Fatal`], since doing it again might do it
    /// twice; whether to is the person's to decide.
    Unanswered,
}

impl Retry {
    /// Whether the operation is given up, and nothing of it stays queued.
    pub fn gives_up(&self) -> bool {
        matches!(self, Retry::Fatal | Retry::Unanswered)
    }

    /// Whether only the person can answer it: sign in again, or allow Mail again. Nothing is
    /// retried until they do.
    pub fn needs_person(&self) -> bool {
        matches!(self, Retry::NeedsReauth | Retry::NeedsGrant)
    }

    /// Whether it is tried again by itself. What is not stays as it is until the person acts.
    pub fn tries_again(&self) -> bool {
        matches!(self, Retry::Now | Retry::After(_))
    }
}

/// How long to wait after `failures` failures in a row: `first`, doubled after each further
/// failure, up to `ceiling`, and never less than `first`.
///
/// Saturating on purpose: a machine left asleep for a week comes back to a failure count whose
/// shift would otherwise wrap and give a *short* wait.
pub fn backoff(failures: u32, first: Duration, ceiling: Duration) -> Duration {
    let doubling = 1u32
        .checked_shl(failures.saturating_sub(1).min(16))
        .unwrap_or(u32::MAX);
    first.saturating_mul(doubling).min(ceiling).max(first)
}

/// Implemented by every error type in the workspace, so a failure can be routed without the
/// caller matching on a crate-specific enum.
pub trait Retryable {
    /// How this failure should be handled.
    fn retry(&self) -> Retry;
}

#[cfg(test)]
mod tests {
    use super::{Retry, backoff};
    use std::time::Duration;

    const fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn only_a_passing_failure_is_tried_again_by_itself() {
        let cases = [
            (Retry::Now, true),
            (Retry::After(secs(5)), true),
            (Retry::NeedsReauth, false),
            (Retry::NeedsGrant, false),
            (Retry::Fatal, false),
            (Retry::Unanswered, false),
        ];
        for (retry, want) in cases {
            assert_eq!(retry.tries_again(), want, "{retry:?}");
        }
    }

    #[test]
    fn backoff_doubles_from_the_first_wait_up_to_the_ceiling() {
        const CASES: &[(u32, u64)] = &[
            (0, 1),
            (1, 1),
            (2, 2),
            (3, 4),
            (12, 2048),
            (13, 3600),
            (u32::MAX, 3600),
        ];
        for (failures, want) in CASES {
            assert_eq!(
                backoff(*failures, secs(1), secs(3600)),
                secs(*want),
                "{failures} failures"
            );
        }
        // A first wait longer than the ceiling is not shortened by it.
        assert_eq!(backoff(1, secs(3600), secs(1800)), secs(3600));
    }
}
