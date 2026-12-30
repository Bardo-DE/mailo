//! When a queued operation that failed is tried again: the wait after a failure, and the wait
//! of one only the person can answer.

use jiff::{SignedDuration, Timestamp};
use mail_domain::Retry;
use std::time::Duration;

/// The wait after the first failure.
const FIRST: Duration = Duration::from_secs(1);

/// The longest wait after any number of failures.
///
/// Capped rather than unbounded because the common cause is a laptop lid, and a user who opens
/// it after a long flight should not wait a day for their mail.
const CEILING: Duration = Duration::from_secs(3600);

/// How far out an operation is parked that waits on the person: to sign in again, or to allow
/// Mail again.
const PARKED: SignedDuration = SignedDuration::from_hours(24);

/// How many failures of a send that is tried again before it is said not to have gone: with the
/// backoff, a quarter of a minute at least, so one try that succeeds seconds later is never said.
const SAID_AFTER: u32 = 5;

/// A wait for the next try this long is said at once, whatever the number of failures.
const SAID_WAIT: SignedDuration = SignedDuration::from_secs(5 * 60);

/// What an operation that has failed, and is still queued, waits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waits {
    /// Its next try.
    Retry,
    /// The person, to sign in or allow Mail again ([`Retry::needs_person`]).
    Person,
}

/// Whether a send that has failed, and is still queued, is worth telling the person has not gone.
/// `waits`, `attempts` and `next_attempt` are its outbox entry's. One that waits on the person is
/// said at once; else it is said after [`SAID_AFTER`] failures, or when the next try is
/// [`SAID_WAIT`] or more away.
pub fn worth_saying(waits: Waits, attempts: u32, next_attempt: Timestamp, now: Timestamp) -> bool {
    waits == Waits::Person
        || attempts >= SAID_AFTER
        || next_attempt.duration_since(now) >= SAID_WAIT
}

/// The wait before retrying an operation that has failed `attempts` times before this failure:
/// 1s, 2s, 4s ... capped at an hour.
pub fn backoff(attempts: u32) -> SignedDuration {
    let wait = mail_domain::retry::backoff(attempts.saturating_add(1), FIRST, CEILING);
    SignedDuration::try_from(wait).unwrap_or(SignedDuration::MAX)
}

/// The wait before retrying an operation that has failed `attempts` times before this failure
/// with `retry`: the backoff, or the delay the failure asked for when that is longer.
pub fn retry_wait(retry: &Retry, attempts: u32) -> SignedDuration {
    let floor = match retry {
        Retry::After(delay) => SignedDuration::try_from(*delay).unwrap_or(SignedDuration::ZERO),
        Retry::Now | Retry::NeedsReauth | Retry::NeedsGrant | Retry::Fatal | Retry::Unanswered => {
            SignedDuration::ZERO
        }
    };
    backoff(attempts).max(floor)
}

/// The wait of an operation left queued for the person to answer ([`Retry::needs_person`]):
/// far enough out that it is not retried in a loop while the prompt is shown.
pub fn park() -> SignedDuration {
    PARKED
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(n: i64) -> SignedDuration {
        SignedDuration::from_secs(n)
    }

    #[test]
    fn the_wait_doubles_from_one_second_and_stops_at_an_hour() {
        const CASES: &[(u32, i64)] = &[
            (0, 1),
            (1, 2),
            (2, 4),
            (11, 2048),
            (12, 3600),
            (u32::MAX, 3600),
        ];
        for (attempts, want) in CASES {
            assert_eq!(backoff(*attempts), secs(*want), "{attempts} attempts");
        }
    }

    #[test]
    fn a_send_is_said_once_it_has_failed_a_while_waits_long_or_waits_on_the_person() {
        let now = Timestamp::UNIX_EPOCH;
        let due = |n| now + secs(n);
        use Waits::{Person, Retry as Next};
        const CASES: &[(Waits, u32, i64, bool)] = &[
            (Person, 0, 86_400, true),
            (Person, 2, 1, true),
            (Next, 1, 1, false),
            (Next, 1, 60, false),
            (Next, 4, 60, false),
            (Next, 5, 1, true),
            // Refused the protocol: a day's wait on the first failure.
            (Next, 1, 86_400, true),
            (Next, 1, 300, true),
        ];
        for (waits, attempts, wait, want) in CASES {
            assert_eq!(
                worth_saying(*waits, *attempts, due(*wait), now),
                *want,
                "{waits:?}, {attempts} attempts, {wait} s"
            );
        }
    }

    #[test]
    fn a_delay_the_failure_asked_for_is_a_floor_under_the_backoff() {
        let after = |s| Retry::After(Duration::from_secs(s));
        assert_eq!(retry_wait(&Retry::Now, 2), secs(4));
        assert_eq!(retry_wait(&after(600), 2), secs(600));
        assert_eq!(retry_wait(&after(2), 3), secs(8));
        assert_eq!(retry_wait(&after(86_400), 0), secs(86_400));
    }
}
