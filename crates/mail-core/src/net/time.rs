//! The one clock async code reads and waits on: [`Clock`].
//!
//! Asking what time it is and waiting for a time to come are the same question, so one value
//! answers both. In the program a [`Clock`] reads the wall for [`Clock::now`] and waits on
//! tokio's timers. The wall is read, not a monotonic clock, because a monotonic clock stops while
//! a laptop is suspended: a scheduled send, a snooze or a token's expiry must see the real time
//! when the machine wakes.
//!
//! In a test a paused [`Clock`] takes its place. It starts at a wall time and moves only as
//! tokio's paused time moves, so under a runtime built with `start_paused(true)` (or
//! `#[tokio::test(start_paused = true)]`) [`Clock::now`] and every timer advance together, an
//! idle wait finishes at once, and a test that needs time to pass says
//! `tokio::time::advance(..)` instead of sleeping.

#[cfg(any(test, feature = "testing"))]
use jiff::SignedDuration;
use jiff::Timestamp;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
#[cfg(any(test, feature = "testing"))]
use tokio::time::Instant;
use tokio::time::Interval;
use tokio::time::error::Elapsed;

/// What time it is, and a way to wait for a time. Cheap to clone; every clone is the same clock.
///
/// There is no `Default`: a caller says which clock it means ([`Clock::system`], or in a test
/// [`Clock::paused`] and [`Clock::at`]).
#[derive(Clone)]
pub struct Clock(Arc<Source>);

enum Source {
    /// The wall.
    System,
    /// A wall time taken together with tokio's instant, so that tokio's elapsed time moves it.
    #[cfg(any(test, feature = "testing"))]
    Anchored { at: Timestamp, from: Instant },
    /// A time the caller keeps: a harness's virtual clock.
    Following(Box<dyn Fn() -> Timestamp + Send + Sync>),
}

impl std::fmt::Debug for Clock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &*self.0 {
            Source::System => f.write_str("Clock::System"),
            #[cfg(any(test, feature = "testing"))]
            Source::Anchored { at, .. } => write!(f, "Clock::Anchored({at})"),
            Source::Following(_) => f.write_str("Clock::Following(..)"),
        }
    }
}

impl Clock {
    /// The wall clock, with tokio's timers: what the program runs on.
    pub fn system() -> Clock {
        Clock(Arc::new(Source::System))
    }

    /// A clock whose time is whatever `now` says, with tokio's timers: for a caller that keeps
    /// the time itself, such as a window harness's virtual clock, or the system's moved by a
    /// fixed offset.
    pub fn following(now: impl Fn() -> Timestamp + Send + Sync + 'static) -> Clock {
        Clock(Arc::new(Source::Following(Box::new(now))))
    }

    /// A clock for a test: the wall's time now, then moved only by tokio's time, which a
    /// runtime built with `start_paused(true)` holds still until it is advanced or idle.
    #[cfg(any(test, feature = "testing"))]
    pub fn paused() -> Clock {
        Clock::at(Timestamp::now())
    }

    /// [`Clock::paused`], starting at `at`.
    #[cfg(any(test, feature = "testing"))]
    pub fn at(at: Timestamp) -> Clock {
        Clock(Arc::new(Source::Anchored {
            at,
            from: Instant::now(),
        }))
    }

    /// Moves a paused runtime's time, and so this clock's, forward by `by`.
    #[cfg(any(test, feature = "testing"))]
    pub async fn advance(&self, by: Duration) {
        tokio::time::advance(by).await;
    }

    /// Now.
    pub fn now(&self) -> Timestamp {
        match &*self.0 {
            Source::System => Timestamp::now(),
            #[cfg(any(test, feature = "testing"))]
            Source::Anchored { at, from } => {
                let elapsed =
                    SignedDuration::try_from(from.elapsed()).unwrap_or(SignedDuration::MAX);
                at.checked_add(elapsed).unwrap_or(Timestamp::MAX)
            }
            Source::Following(now) => now(),
        }
    }

    /// Waits for `duration`.
    pub async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }

    /// Waits until this clock reads `at`; at once when it already does or has.
    pub async fn sleep_until(&self, at: Timestamp) {
        let wait = Duration::try_from(at.duration_since(self.now())).unwrap_or(Duration::ZERO);
        tokio::time::sleep(wait).await;
    }

    /// Runs `future` for at most `duration`.
    ///
    /// # Errors
    /// [`Elapsed`] when `duration` passes first.
    pub async fn timeout<F: Future>(
        &self,
        duration: Duration,
        future: F,
    ) -> Result<F::Output, Elapsed> {
        tokio::time::timeout(duration, future).await
    }

    /// A stream of ticks `period` apart, the first at once.
    pub fn interval(&self, period: Duration) -> Interval {
        tokio::time::interval(period)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[tokio::test(start_paused = true)]
    async fn a_paused_clock_and_its_sleeps_move_together() {
        let clock = Clock::paused();
        let start = clock.now();
        clock.sleep(SECOND * 90).await;
        assert_eq!(
            clock.now().duration_since(start),
            SignedDuration::from_secs(90)
        );
        clock.advance(SECOND * 30).await;
        assert_eq!(
            clock.now().duration_since(start),
            SignedDuration::from_secs(120)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn sleeping_until_a_past_instant_is_ready_at_once() {
        let clock = Clock::at("2026-01-02T03:04:05Z".parse().unwrap());
        let before = clock.now();
        clock
            .sleep_until(before - SignedDuration::from_hours(1))
            .await;
        assert_eq!(clock.now(), before);
        clock
            .sleep_until(before + SignedDuration::from_mins(5))
            .await;
        assert_eq!(clock.now(), before + SignedDuration::from_mins(5));
    }

    #[tokio::test(start_paused = true)]
    async fn a_timeout_fires_after_the_time_is_advanced() {
        let clock = Clock::paused();
        let waiting = tokio::spawn({
            let clock = clock.clone();
            async move {
                clock
                    .timeout(SECOND * 10, std::future::pending::<()>())
                    .await
            }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        clock.advance(SECOND * 11).await;
        assert!(waiting.await.unwrap().is_err());
        assert_eq!(clock.timeout(SECOND, async { 7 }).await.unwrap(), 7);
    }

    #[tokio::test(start_paused = true)]
    async fn an_interval_ticks_on_the_clocks_time() {
        let clock = Clock::paused();
        let start = clock.now();
        let mut every = clock.interval(SECOND * 5);
        every.tick().await;
        every.tick().await;
        assert_eq!(
            clock.now().duration_since(start),
            SignedDuration::from_secs(5)
        );
    }

    #[test]
    fn a_following_clock_says_what_it_is_told() {
        let at: Timestamp = "2026-01-02T03:04:05Z".parse().unwrap();
        assert_eq!(Clock::following(move || at).now(), at);
    }

    #[test]
    fn the_system_clock_reads_the_wall() {
        let gap = Clock::system().now().duration_since(Timestamp::now()).abs();
        assert!(gap < SignedDuration::from_secs(1));
    }
}
