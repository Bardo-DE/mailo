//! When a queued operation that failed is tried again: the wait after a failure, and the wait
//! of one only the person can answer.

use jiff::SignedDuration;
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
        Retry::Now | Retry::NeedsReauth | Retry::NeedsGrant | Retry::Fatal => SignedDuration::ZERO,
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
    fn a_delay_the_failure_asked_for_is_a_floor_under_the_backoff() {
        let after = |s| Retry::After(Duration::from_secs(s));
        assert_eq!(retry_wait(&Retry::Now, 2), secs(4));
        assert_eq!(retry_wait(&after(600), 2), secs(600));
        assert_eq!(retry_wait(&after(2), 3), secs(8));
        assert_eq!(retry_wait(&after(86_400), 0), secs(86_400));
    }

    #[test]
    fn what_waits_on_the_person_is_parked_for_a_day() {
        assert_eq!(park(), SignedDuration::from_hours(24));
        assert!(Retry::NeedsReauth.needs_person() && Retry::NeedsGrant.needs_person());
    }
}
