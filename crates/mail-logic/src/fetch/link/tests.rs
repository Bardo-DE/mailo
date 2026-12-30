//! The transition table, row by row.

use super::*;

const EVERY: Duration = Duration::from_secs(300);

fn t(minute: i8, second: i8) -> Timestamp {
    jiff::civil::date(2026, 10, 1)
        .at(12, minute, second, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn current(at: Timestamp, live: Live) -> Link {
    Link::Current {
        at,
        trouble: vec![],
        live,
    }
}

fn waiting(until: Timestamp, failures: u32) -> Link {
    Link::Waiting {
        until,
        why: Pause::Unreachable,
        failures,
        first: First::No,
    }
}

fn syncing(first: First, after: Link) -> Link {
    Link::Syncing {
        first,
        step: Step::Connecting,
        count: None,
        after: Box::new(after),
    }
}

fn broken() -> Link {
    Link::Broken {
        why: "no".into(),
        first: First::No,
    }
}

fn signin() -> Link {
    Link::NeedsSignIn {
        why: "rejected".into(),
        first: First::No,
    }
}

fn failed(retry: Retry, pause: Pause) -> Event {
    Event::Failed {
        retry,
        why: "why".into(),
        pause,
    }
}

fn go(link: &Link, event: Event, now: Timestamp) -> (Link, Vec<Effect>) {
    step(link, event, now, EVERY)
}

#[test]
fn start_from_resting_states_begins_a_pass() {
    let now = t(10, 0);
    let cases = [
        (Link::Fresh, First::Yes),
        (current(t(0, 0), Live::Polling), First::No),
        (waiting(t(20, 0), 2), First::No),
    ];
    for (from, first) in cases {
        for trigger in [Trigger::Poll, Trigger::Push, Trigger::Manual, Trigger::Due] {
            let (to, fx) = go(&from, Event::Start(trigger), now);
            assert_eq!(to, syncing(first, from.clone()), "{from:?} {trigger:?}");
            assert_eq!(fx, vec![Effect::RunPass]);
        }
    }
}

#[test]
fn stepping_updates_step_and_count() {
    let running = syncing(First::Yes, Link::Fresh);
    let count = Some(Count { done: 3, of: 10 });
    let (to, fx) = go(&running, Event::Stepped(Step::Bodies, count), t(1, 0));
    assert_eq!(
        to,
        Link::Syncing {
            first: First::Yes,
            step: Step::Bodies,
            count,
            after: Box::new(Link::Fresh)
        }
    );
    assert!(fx.is_empty());
}

#[test]
fn finishing_polls_again_after_the_interval() {
    let now = t(3, 0);
    let trouble = vec![Trouble {
        mailbox: Some("A".into()),
        retry: Retry::Now,
        why: Some("x".into()),
    }];
    let (to, fx) = go(
        &syncing(First::Yes, Link::Fresh),
        Event::Finished {
            trouble: trouble.clone(),
        },
        now,
    );
    assert_eq!(
        to,
        Link::Current {
            at: now,
            trouble,
            live: Live::Polling
        }
    );
    assert_eq!(fx, vec![Effect::WakeAt(t(8, 0))]);
}

#[test]
fn finishing_carries_push_and_sets_the_silence_timer() {
    let now = t(3, 0);
    let running = syncing(First::No, current(t(0, 0), Live::Pushed));
    let (to, fx) = go(&running, Event::Finished { trouble: vec![] }, now);
    assert_eq!(to, current(now, Live::Pushed));
    // Not the poll interval: a watch's own looks come every `IDLE_REARM`, and this is only for
    // when they stop coming.
    assert_eq!(fx, vec![Effect::WakeAt(t(33, 0))]);
}

#[test]
fn finishing_resets_failures() {
    let running = syncing(First::No, waiting(t(0, 0), 6));
    let (to, _) = go(&running, Event::Finished { trouble: vec![] }, t(1, 0));
    assert_eq!(to, current(t(1, 0), Live::Polling));
    let (again, _) = go(&to, Event::Start(Trigger::Poll), t(1, 0));
    let (to, _) = go(
        &again,
        failed(Retry::After(secs(0)), Pause::Unreachable),
        t(2, 0),
    );
    assert_eq!(to, waiting(t(7, 0), 1));
}

#[test]
fn failing_now_again_and_again_backs_off_after_the_second() {
    // Interval 5 minutes: a few seconds once, then the same doubling as any other failure.
    let mut link = current(t(0, 0), Live::Polling);
    let mut now = t(0, 0);
    let mut waits = vec![];
    for _ in 0..5 {
        let (running, _) = go(&link, Event::Start(Trigger::Poll), now);
        let (next, _) = go(&running, failed(Retry::Now, Pause::Unreachable), now);
        let Link::Waiting { until, .. } = next else {
            panic!("{next:?}")
        };
        waits.push(until.duration_since(now).as_secs());
        now = until;
        link = next;
    }
    assert_eq!(waits, vec![5, 600, 1200, 1800, 1800]);
}

#[test]
fn failing_after_doubles_to_the_ceiling() {
    // Interval 5 minutes: 5, 10, 20, then the 30 minute ceiling, and it stays there.
    let mut link = current(t(0, 0), Live::Polling);
    let mut now = t(0, 0);
    let mut waits = vec![];
    for _ in 0..6 {
        let (running, _) = go(&link, Event::Start(Trigger::Poll), now);
        let (next, _) = go(
            &running,
            failed(Retry::After(secs(1)), Pause::Unreachable),
            now,
        );
        let Link::Waiting { until, .. } = next else {
            panic!("{next:?}")
        };
        waits.push(until.duration_since(now).as_mins());
        now = until;
        link = next;
    }
    assert_eq!(waits, vec![5, 10, 20, 30, 30, 30]);
}

#[test]
fn the_named_wait_is_a_floor() {
    let (to, _) = go(
        &syncing(First::No, Link::Fresh),
        failed(Retry::After(secs(900)), Pause::ServerBusy { said: None }),
        t(0, 0),
    );
    assert_eq!(
        to,
        Link::Waiting {
            until: t(15, 0),
            why: Pause::ServerBusy { said: None },
            failures: 1,
            first: First::No
        }
    );
}

#[test]
fn an_ordinary_named_wait_is_capped_but_a_throttle_is_honoured_in_full() {
    let hours = Retry::After(secs(3 * 3600));
    let running = syncing(First::No, Link::Fresh);
    let (to, _) = go(&running, failed(hours.clone(), Pause::Unreachable), t(0, 0));
    assert_eq!(
        to,
        Link::Waiting {
            until: t(30, 0),
            why: Pause::Unreachable,
            failures: 1,
            first: First::No
        }
    );
    let (to, fx) = go(&running, failed(hours, Pause::Throttled), t(0, 0));
    let until = t(0, 0) + SignedDuration::from_hours(3);
    assert_eq!(
        to,
        Link::Waiting {
            until,
            why: Pause::Throttled,
            failures: 1,
            first: First::No
        }
    );
    assert_eq!(fx, vec![Effect::WakeAt(until)]);
}

#[test]
fn a_huge_wait_does_not_overflow() {
    let (to, _) = go(
        &syncing(First::No, Link::Fresh),
        failed(Retry::After(Duration::MAX), Pause::Throttled),
        t(0, 0),
    );
    assert!(matches!(to, Link::Waiting { .. }));
}

#[test]
fn rejection_and_fatal_stop_without_a_wake() {
    let running = syncing(First::No, Link::Fresh);
    let (to, fx) = go(
        &running,
        Event::Failed {
            retry: Retry::NeedsReauth,
            why: "bad".into(),
            pause: Pause::Unreachable,
        },
        t(0, 0),
    );
    assert_eq!(
        (to, fx),
        (
            Link::NeedsSignIn {
                why: "bad".into(),
                first: First::No
            },
            vec![]
        )
    );
    // A grant withdrawn is its own stop: allowing Mail again, not signing in, starts it again.
    let (to, fx) = go(
        &running,
        failed(Retry::NeedsGrant, Pause::Unreachable),
        t(0, 0),
    );
    assert!(matches!(to, Link::NeedsAllow { .. }), "{to:?}");
    assert!(fx.is_empty());
    assert_eq!(
        go(&to, Event::Start(Trigger::Poll), t(0, 1)),
        (to.clone(), vec![])
    );
    let (again, _) = go(&to, Event::SignedIn, t(0, 1));
    assert!(again.is_busy(), "{again:?}");
    let (to, fx) = go(&running, failed(Retry::Fatal, Pause::Unreachable), t(0, 0));
    assert_eq!(
        (to, fx),
        (
            Link::Broken {
                why: "why".into(),
                first: First::No
            },
            vec![]
        )
    );
}

#[test]
fn cancel_returns_to_where_it_began() {
    for (first, from) in [
        (First::Yes, Link::Fresh),
        (First::No, Link::Fresh),
        (First::No, current(t(0, 0), Live::Pushed)),
        (First::No, waiting(t(9, 0), 3)),
    ] {
        let (to, fx) = go(&syncing(first, from.clone()), Event::Cancel, t(1, 0));
        assert_eq!((to, fx), (from, vec![Effect::CancelPass]), "{first:?}");
    }
}

/// Push spares the poll, not the look: a pushed account whose watch has said nothing for
/// [`PUSH_SILENCE`] is passed anyway. Forty hours of a silent IDLE went unnoticed without this.
#[test]
fn tick_runs_a_pass_once_it_is_due_and_not_before() {
    assert!(
        PUSH_SILENCE > super::IDLE_REARM,
        "a watch's own look comes first"
    );
    assert!(PUSH_SILENCE > EVERY);
    let cases = [
        (
            "a polled link, after the interval",
            current(t(0, 0), Live::Polling),
            t(4, 59),
            t(5, 0),
        ),
        (
            "a pushed link, once push has gone silent",
            current(t(0, 0), Live::Pushed),
            t(29, 59),
            t(30, 0),
        ),
        ("a waiting link", waiting(t(10, 0), 2), t(9, 59), t(10, 0)),
    ];
    for (case, link, early, due) in cases {
        assert_eq!(
            go(&link, Event::Tick, early),
            (link.clone(), vec![]),
            "{case}"
        );
        let (to, fx) = go(&link, Event::Tick, due);
        assert_eq!(
            (to, fx),
            (syncing(First::No, link), vec![Effect::RunPass]),
            "{case}"
        );
    }
}

#[test]
fn signing_in_starts_a_pass() {
    let (to, fx) = go(&signin(), Event::SignedIn, t(0, 0));
    assert_eq!(
        (to, fx),
        (syncing(First::No, signin()), vec![Effect::RunPass])
    );
}

/// A link given up on is tried again with a new sign-in.
#[test]
fn signing_in_tries_an_account_given_up_on() {
    let (to, fx) = go(&broken(), Event::SignedIn, t(0, 0));
    assert_eq!(
        (to, fx),
        (syncing(First::No, broken()), vec![Effect::RunPass])
    );
}

/// Only a pass that finished after the sign-in says it worked.
#[test]
fn a_sign_in_is_proven_by_a_pass_that_finishes_after_it() {
    let then = current(t(0, 0), Live::Polling);
    let cases = [
        (
            "the pass it had already",
            current(t(0, 0), Live::Polling),
            &then,
            false,
        ),
        ("a later one", current(t(1, 0), Live::Polling), &then, true),
        ("refused again", signin(), &signin(), false),
        (
            "being tried",
            syncing(First::No, signin()),
            &signin(),
            false,
        ),
        ("finished", current(t(1, 0), Live::Polling), &signin(), true),
    ];
    for (case, link, then, want) in cases {
        assert_eq!(link.passed_since(then), want, "{case}");
    }
}

/// What a link at `first` rests as, for each way a first pass can fail.
fn failures_from_fresh() -> Vec<(&'static str, Event)> {
    vec![
        (
            "unreachable",
            failed(Retry::After(secs(5)), Pause::Unreachable),
        ),
        ("dropped", failed(Retry::Now, Pause::Unreachable)),
        ("rejected", failed(Retry::NeedsReauth, Pause::Unreachable)),
        (
            "fatal",
            failed(Retry::Fatal, Pause::ServerBusy { said: None }),
        ),
    ]
}

#[test]
fn a_retry_after_a_failed_first_pass_is_still_the_first() {
    // The list says "Empty" if it is not: nothing has ever been fetched, so a skeleton is the
    // truth. Every way the first pass can fail, then every way back into a pass.
    for (name, event) in failures_from_fresh() {
        let (resting, _) = go(&syncing(First::Yes, Link::Fresh), event, t(0, 0));
        assert_eq!(
            resting.first(),
            First::Yes,
            "{name}: failing forgot it was the first"
        );
        let start = match resting {
            Link::NeedsSignIn { .. } => Event::SignedIn,
            _ => Event::Start(Trigger::Manual),
        };
        let (again, fx) = go(&resting, start, t(10, 0));
        assert_eq!(fx, vec![Effect::RunPass], "{name}");
        assert!(
            matches!(
                again,
                Link::Syncing {
                    first: First::Yes,
                    ..
                }
            ),
            "{name}: the retry is not the first pass: {again:?}"
        );
    }
}

#[test]
fn a_retry_that_waits_twice_is_still_the_first_until_one_finishes() {
    let (first, _) = go(
        &syncing(First::Yes, Link::Fresh),
        failed(Retry::After(secs(5)), Pause::Unreachable),
        t(0, 0),
    );
    let (second, _) = go(&first, Event::Tick, t(10, 0));
    let (again, _) = go(
        &second,
        failed(Retry::After(secs(5)), Pause::Unreachable),
        t(10, 1),
    );
    assert_eq!(again.first(), First::Yes);
    let (running, _) = go(&again, Event::Tick, t(40, 0));
    let (done, _) = go(&running, Event::Finished { trouble: vec![] }, t(41, 0));
    assert_eq!(done.first(), First::No, "a finished pass ends it");
}

#[test]
fn an_account_that_has_been_fetched_never_goes_back_to_first() {
    let (resting, _) = go(
        &syncing(First::No, current(t(0, 0), Live::Polling)),
        failed(Retry::After(secs(5)), Pause::Unreachable),
        t(1, 0),
    );
    assert_eq!(resting.first(), First::No);
    let (again, _) = go(&resting, Event::Start(Trigger::Manual), t(2, 0));
    assert!(matches!(
        again,
        Link::Syncing {
            first: First::No,
            ..
        }
    ));
}

#[test]
fn a_broken_link_starts_only_for_what_a_person_asked() {
    let link = broken();
    for trigger in [Trigger::Poll, Trigger::Push] {
        assert_eq!(
            go(&link, Event::Start(trigger), t(0, 0)),
            (link.clone(), vec![])
        );
    }
    for trigger in [Trigger::Manual, Trigger::Due] {
        assert_eq!(
            go(&link, Event::Start(trigger), t(0, 0)),
            (syncing(First::No, link.clone()), vec![Effect::RunPass])
        );
    }
}

#[test]
fn live_changes_update_a_current_link() {
    let link = current(t(0, 0), Live::Polling);
    assert_eq!(
        go(&link, Event::Live(Live::Pushed), t(1, 0)),
        (
            current(t(0, 0), Live::Pushed),
            vec![Effect::WakeAt(t(30, 0))]
        )
    );
    let (to, fx) = go(
        &current(t(0, 0), Live::Pushed),
        Event::Live(Live::Polling),
        t(1, 0),
    );
    assert_eq!((to, fx), (link.clone(), vec![Effect::WakeAt(t(5, 0))]));
    assert_eq!(
        go(&link, Event::Live(Live::Polling), t(1, 0)),
        (link, vec![])
    );
}

#[test]
fn live_while_running_is_kept_for_the_finish() {
    let running = syncing(First::No, current(t(0, 0), Live::Polling));
    let (running, fx) = go(&running, Event::Live(Live::Pushed), t(1, 0));
    assert!(fx.is_empty());
    let (to, _) = go(&running, Event::Finished { trouble: vec![] }, t(2, 0));
    assert_eq!(to, current(t(2, 0), Live::Pushed));
}

#[test]
fn events_that_do_not_apply_do_nothing() {
    let running = syncing(First::No, Link::Fresh);
    let rest = [
        // A second start is the same request.
        (running, Event::Start(Trigger::Manual)),
        // Only signing in moves a link that needs it.
        (signin(), Event::Start(Trigger::Manual)),
        (signin(), Event::Tick),
        (signin(), Event::Cancel),
        (signin(), Event::Finished { trouble: vec![] }),
        (signin(), Event::Stepped(Step::Flags, None)),
        (Link::Fresh, Event::Tick),
        (Link::Fresh, Event::Cancel),
        (Link::Fresh, Event::Finished { trouble: vec![] }),
        (current(t(0, 0), Live::Polling), Event::Cancel),
        (current(t(0, 0), Live::Polling), Event::SignedIn),
        (waiting(t(9, 0), 1), Event::SignedIn),
        (waiting(t(9, 0), 1), Event::Live(Live::Pushed)),
        (broken(), Event::Tick),
    ];
    for (link, event) in rest {
        assert_eq!(
            go(&link, event.clone(), t(1, 0)),
            (link.clone(), vec![]),
            "{link:?} {event:?}"
        );
    }
}

#[test]
fn backoff_is_table_driven() {
    const CASES: &[(u32, u64)] = &[
        (0, 300),
        (1, 300),
        (2, 600),
        (3, 1200),
        (4, 1800),
        (17, 1800),
        (u32::MAX, 1800),
    ];
    for (failures, want) in CASES {
        assert_eq!(
            backoff(*failures, EVERY),
            secs(*want),
            "{failures} failures"
        );
    }
    // An interval longer than the ceiling is not shortened by it.
    assert_eq!(backoff(1, secs(3600)), secs(3600));
}

#[test]
fn a_servers_words_are_kept_as_one_short_plain_line() {
    let long = "x".repeat(300);
    let cut = format!("{}\u{2026}", "x".repeat(100));
    let cases = [
        ("[UNAVAILABLE] Down for repair.", Some("Down for repair")),
        ("Try  later\r\nplease", Some("Try later please")),
        ("safe\u{202e}desrever", Some("safe desrever")),
        (long.as_str(), Some(cut.as_str())),
        ("[INUSE]", None),
        ("[never closed", Some("[never closed")),
        ("", None),
    ];
    for (text, said) in cases {
        assert_eq!(
            Pause::busy(text),
            Pause::ServerBusy {
                said: said.map(str::to_owned)
            },
            "{text:?}"
        );
    }
}
