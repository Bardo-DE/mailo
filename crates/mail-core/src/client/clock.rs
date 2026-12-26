//! When what is read by the clock changes on its own: a snoozed conversation coming back, and a
//! vacation reply starting or ending.
//!
//! The client marks stale what reads the clock ([`Changed::clock`]) at that moment, in a task
//! of its own, so a list holding snoozed mail shows it come back on time with
//! no caller keeping a timer. The moment is found again whenever a commit touches the
//! conversations or the rules, or the clock is moved.

use crate::client::handle::{Shared, survive};
use crate::client::{Changed, Watch};
use crate::runtime::Logged;
use jiff::Timestamp;
use mail_store::Store;
use std::sync::Arc;
use std::time::Duration;

/// The longest the task waits without looking again. A wait is measured on a clock that stops
/// while the machine is suspended, so a snooze that ended during a suspend comes back at most
/// this long after the machine wakes.
const LONGEST: Duration = Duration::from_secs(300);

/// What has to move for the next moment to be found again: a commit that touched the
/// conversations or the rules, or the clock.
pub(crate) const MOVES: Watch = Watch::THREADS.union(Watch::CLOCK).union(Watch::RULES);

/// The next moment, after `now`, that what reads the clock reads differently: the earliest
/// snooze still ahead, or start or end of a vacation reply. None, with the reason logged, when
/// the store cannot say.
pub(crate) async fn next(store: &Store, now: Timestamp) -> Option<Timestamp> {
    let found = async {
        let mut read = store.read().await?;
        let mut next = crate::snooze::next_wake(&mut read, now).await?;
        for account in mail_store::account::list(&mut read).await? {
            if let Some(reply) = mail_store::rule::vacation(&mut read, &account.id).await? {
                next = next.into_iter().chain(reply.next_turn(now)).min();
            }
        }
        Ok::<_, mail_store::StoreError>(next)
    }
    .await;
    found.or_log("the next moment on the clock could not be found")?
}

/// How long to wait from `now` until `next`, never longer than [`LONGEST`].
fn wait(next: Option<Timestamp>, now: Timestamp) -> Duration {
    next.map_or(LONGEST, |at| {
        Duration::try_from(at.duration_since(now))
            .unwrap_or(Duration::ZERO)
            .min(LONGEST)
    })
}

/// Start the clock task, which ends when the client stops.
pub(crate) fn start(shared: &Arc<Shared>) {
    shared.task(|shared| async move {
        while !shared.stopping() {
            let next = survive(
                "finding the next moment on the clock",
                next(shared.store(), shared.now()),
            )
            .await
            .flatten();
            shared.clock_sleep(wait(next, shared.now())).await;
            // Woken early or not: a moment passed meanwhile is marked, so a commit that came
            // with it does not hide it.
            if next.is_some_and(|at| at <= shared.now()) {
                shared.invalidate(Changed::clock());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minute: i64) -> Timestamp {
        jiff::civil::date(2026, 10, 1)
            .at(12, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
            + jiff::SignedDuration::from_mins(minute)
    }

    #[test]
    fn the_clock_sleeps_until_the_next_snooze_ends_within_bounds() {
        let cases = [
            ("nothing snoozed", None, LONGEST),
            ("a minute away", Some(at(1)), Duration::from_secs(60)),
            ("an hour away", Some(at(60)), LONGEST),
            ("already gone", Some(at(-1)), Duration::ZERO),
        ];
        for (name, next, want) in cases {
            assert_eq!(wait(next, at(0)), want, "{name}");
        }
    }
}
