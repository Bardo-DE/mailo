//! Letting a `VirtualDom` finish what it was asked, in the four ways a test waits.
//!
//! Every test module used to carry its own `settle`, and they came in three kinds: render until
//! the dom goes quiet ([`settle_quiet`]), render for a fixed stretch of the clock
//! ([`settle_for`]), and render until the page says it is done ([`settle_until`]). What differed
//! between copies of one kind was a number.
//!
//! The fourth is for a test that looks at a state lasting only until one of the UI kit's timers
//! fires, a row's exit under way: on the wall clock a loaded machine lets the timer run out
//! before the test's next step, so the test installs a [`VirtualClock`] before it builds the dom
//! and moves it itself ([`step_clock_until_read`], [`step_clock`]). The UI kit's timers then wait for the
//! test, and everything else (the store, the dom's own tasks) still runs on real time.

use super::dom::{Seen, rebuild_into};
use base_machine::time::clock::VirtualClock;
use dioxus::core::VirtualDom;
use std::time::Duration;

/// Render whatever the dom has pending until it has been quiet for 80 ms, for at most twelve
/// renders once its store is read. What a test calls after an event whose work is a task or two.
pub(in crate::ui) async fn settle_quiet(dom: &mut VirtualDom) {
    settle_quiet_seen(dom).await;
}

/// [`settle_quiet`], handing back what the renders drew.
pub(in crate::ui) async fn settle_quiet_seen(dom: &mut VirtualDom) -> Seen {
    let mut seen = Seen::default();
    let bound = std::time::Instant::now() + STORE_BOUND;
    let mut left = 12;
    while left > 0 && work_within(dom, QUIET).await {
        let mut more = Seen::default();
        dom.render_immediate(&mut more);
        seen = seen.merge(more);
        // What the client is still reading is drawn piece by piece, in more pieces the busier the
        // machine: only a dom that keeps working with nothing left to read is one to give up on.
        if !reading(dom) || std::time::Instant::now() >= bound {
            left -= 1;
        }
    }
    let mut last = Seen::default();
    dom.render_immediate(&mut last);
    seen.merge(last)
}

/// How long the dom is quiet before it is settled, once its store is.
const QUIET: Duration = Duration::from_millis(80);

/// How long a settle waits on a store still reading or writing, in the machine's time.
const STORE_BOUND: Duration = Duration::from_secs(10);

/// Whether the dom's client is reading or writing its store.
fn reading(dom: &VirtualDom) -> bool {
    dom.in_scope(dioxus::core::ScopeId::ROOT, || {
        dioxus::prelude::try_consume_context::<mail_core::client::Client>()
    })
    .is_some_and(|client| !client.source().quiet())
}

/// Whether the dom has work within `span` of the machine's time, not counting the time its client
/// is reading or writing: that is answered from SQLite's own threads, later on a loaded machine,
/// and a quiet spell is only one once nothing is. A spell is also [`TURNS`] looks long: a process
/// kept off its cores for the whole span has looked once, and what was read last has not been
/// handed to the dom yet. The dom's tasks are polled without parking the runtime, which on a
/// paused clock would move the clock on: a settle waits for what was asked, and leaves the test's
/// time where it was.
pub(in crate::ui) async fn work_within(dom: &mut VirtualDom, span: Duration) -> bool {
    let bound = std::time::Instant::now() + STORE_BOUND;
    let mut until = std::time::Instant::now() + span;
    let mut turns = 0;
    loop {
        if tokio::time::timeout(Duration::ZERO, dom.wait_for_work())
            .await
            .is_ok()
        {
            return true;
        }
        let now = std::time::Instant::now();
        if reading(dom) && now < bound {
            until = now + span;
            turns = 0;
        } else if now >= until && turns >= TURNS {
            return false;
        }
        // The client's tasks run on this thread when it yields; SQLite answers from its own.
        std::thread::sleep(Duration::from_millis(1));
        turns += 1;
        tokio::task::yield_now().await;
    }
}

/// How many looks in a row must find nothing for a dom to be quiet: enough for what was read to
/// pass through the client's tasks, and a quarter of a second at most where the shortest sleep is
/// some fifteen milliseconds, as on Windows.
const TURNS: u32 = 16;

/// How long a test waits for what must come, in the machine's time: far longer than it takes, as
/// it only tells a hang from a busy machine.
pub(in crate::ui) const WAIT_BOUND: Duration = Duration::from_secs(30);

/// [`rebuild_into`], then the renders until the dom is quiet, what both drew: the first paint shows
/// what the client has not read yet as empty, and the elements of what it reads are in the second.
pub(in crate::ui) async fn rebuild_settled(dom: &mut VirtualDom) -> Seen {
    let first = rebuild_into(dom);
    first.merge(settle_quiet_seen(dom).await)
}

/// Render for `span` of the clock, however quiet the dom is meanwhile: a test of something that
/// happens after a delay waits for the delay, and a quiet dom is not a finished one. Then
/// [`settle_quiet`], since on a loaded machine what was asked can outlast any span.
pub(in crate::ui) async fn settle_for(dom: &mut VirtualDom, seen: &mut Seen, span: Duration) {
    let until = tokio::time::Instant::now() + span;
    loop {
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(left, dom.wait_for_work()).await;
        dom.render_immediate(seen);
    }
    let rest = settle_quiet_seen(dom).await;
    *seen = std::mem::take(seen).merge(rest);
}

/// Render until the dom has been quiet for `quiet` and `done` says it is finished, for at most
/// `bound` of the machine's own time (a paused tokio clock does not count). Panics with the page
/// if it is not, so a hang reads as one.
pub(in crate::ui) async fn settle_until(
    dom: &mut VirtualDom,
    seen: &mut Seen,
    quiet: Duration,
    bound: Duration,
    done: impl Fn(&VirtualDom) -> bool,
) {
    settle_until_read(dom, seen, quiet, bound, async |dom| done(dom)).await;
}

/// [`settle_until`], for a `done` that reads the store, as a test of what a write left does.
pub(in crate::ui) async fn settle_until_read(
    dom: &mut VirtualDom,
    seen: &mut Seen,
    quiet: Duration,
    bound: Duration,
    done: impl AsyncFn(&VirtualDom) -> bool,
) {
    let started = std::time::Instant::now();
    loop {
        if tokio::time::timeout(quiet, dom.wait_for_work())
            .await
            .is_ok()
        {
            dom.render_immediate(seen);
        } else if done(dom).await {
            return;
        }
        assert!(
            started.elapsed() < bound,
            "the page was still working after {bound:?}:\n{}",
            dioxus_ssr::render(dom)
        );
    }
}

/// Step the UI kit's `clock` timer by timer until `done` holds, rendering until quiet after each
/// step, for at most `bound` of that clock. While no timer is waiting, the dom's other work (a
/// store write, a reload) is waited for on real time instead, for at most ten seconds of it.
/// Panics with the page if `done` never holds.
pub(in crate::ui) async fn step_clock_until_read(
    dom: &mut VirtualDom,
    clock: &VirtualClock,
    bound: Duration,
    done: impl AsyncFn(&VirtualDom) -> bool,
) {
    let end = clock.elapsed().saturating_add(bound);
    let started = std::time::Instant::now();
    loop {
        settle_quiet(dom).await;
        if done(dom).await {
            return;
        }
        match clock.next_due().filter(|due| *due <= end) {
            Some(due) => clock.advance_to(due),
            None => assert!(
                started.elapsed() < Duration::from_secs(10),
                "the page never got there within {bound:?} of the UI kit's clock:\n{}",
                dioxus_ssr::render(dom)
            ),
        }
    }
}

/// Move the UI kit's `clock` on by `span`, stopping at each timer due inside it, in order, and at
/// the span's end; at each stop render until quiet and hand `each` the page.
pub(in crate::ui) async fn step_clock(
    dom: &mut VirtualDom,
    clock: &VirtualClock,
    span: Duration,
    mut each: impl FnMut(&str),
) {
    let end = clock.elapsed().saturating_add(span);
    loop {
        settle_quiet(dom).await;
        each(&dioxus_ssr::render(dom));
        match clock.next_due().filter(|due| *due < end) {
            Some(due) => clock.advance_to(due),
            None if clock.elapsed() < end => clock.advance_to(end),
            None => return,
        }
    }
}
