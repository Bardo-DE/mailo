//! The scheduler's tables, and its loop with a host of the test's own: passes that end as
//! scripted, nothing that reaches a server.

use super::*;
use crate::runtime::fetch::{First, Pause, Step};
use mail_domain::SyncCursor;
use mail_domain::id::account_id_from_uuid;
use mail_domain::{MailboxRef, Retry};
use mail_store::testing::{add, queue_until};
use std::collections::BTreeSet;
use std::sync::Mutex;

fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000e9"))
}

fn acct_new() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
}
fn acct_known() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a2"))
}
fn acct_gone() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a3"))
}

fn at(second: i64) -> Timestamp {
    jiff::civil::date(2026, 10, 1)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
        + SignedDuration::from_secs(second)
}

fn current(live: Live) -> Link {
    Link::Current {
        at: at(0),
        trouble: vec![],
        live,
    }
}

fn waiting() -> Link {
    Link::Waiting {
        until: at(5),
        why: Pause::Unreachable,
        failures: 1,
        first: First::No,
    }
}

fn syncing_over(after: Link) -> Link {
    Link::Syncing {
        first: First::No,
        step: Step::Connecting,
        count: None,
        after: Box::new(after),
    }
}

fn finished() -> Event {
    Event::Finished { trouble: vec![] }
}

// --- timers -----------------------------------------------------------------------------

#[test]
fn a_wake_sleeps_until_its_time_and_a_moment_over() {
    const CASES: &[(i64, Duration)] = &[(0, SLACK), (-30, SLACK)];
    for (offset, expected) in CASES {
        assert_eq!(delay(at(*offset), at(0)), *expected, "{offset} s from now");
    }
    assert_eq!(delay(at(300), at(0)), Duration::from_secs(300) + SLACK);
}

#[test]
fn a_wake_at_the_end_of_time_is_capped_not_overflowed() {
    assert_eq!(delay(Timestamp::MAX, at(0)), FAR + SLACK);
}

#[test]
fn a_newer_wait_makes_the_older_one_stale() {
    let generations = Generations::default();
    let first = generations.next(&acct_account());
    assert!(generations.current(&acct_account(), first));
    let second = generations.next(&acct_account());
    assert!(!generations.current(&acct_account(), first));
    assert!(generations.current(&acct_account(), second));
    generations.forget(&acct_account());
    assert!(!generations.current(&acct_account(), second));
}

// --- the live watch's tables ------------------------------------------------------------

#[test]
fn what_a_watch_hears_is_what_the_link_is_told() {
    let table = [
        (Heard::Established, Event::Live(Live::Pushed)),
        (Heard::Mail, Event::Start(Trigger::Push)),
        (Heard::Interval, Event::Start(Trigger::Poll)),
    ];
    for (heard, event) in table {
        assert_eq!(event_for(heard), event, "{heard:?}");
    }
}

#[test]
fn reconnecting_backs_off_and_never_spins() {
    let floor = Duration::from_secs(5);
    let waits: Vec<u64> = (1..=12)
        .map(|n| reconnect(n, &Retry::Now, floor).wait.as_secs())
        .collect();
    assert_eq!(
        waits,
        [5, 10, 20, 40, 80, 160, 320, 640, 1280, 1800, 1800, 1800]
    );
    assert!(waits.iter().all(|wait| *wait >= floor.as_secs()));
    // The server's own ask is a floor under the schedule, not a replacement for it.
    let asked = Retry::After(Duration::from_secs(90));
    assert_eq!(reconnect(1, &asked, floor).wait, Duration::from_secs(90));
    // At the fifth loss the schedule says 80 s, and the server's 90 s is longer.
    assert_eq!(reconnect(5, &asked, floor).wait, Duration::from_secs(90));
}

#[test]
fn a_refused_sign_in_is_never_retried_in_a_loop() {
    let floor = Duration::from_secs(5);
    let refused = reconnect(1, &Retry::NeedsReauth, floor);
    assert_eq!(refused.wait, fetch::BACKOFF_CEILING);
    assert_eq!(refused.nudge, Some(Event::Start(Trigger::Poll)));
    let unsupported = reconnect(1, &Retry::Fatal, floor);
    assert_eq!(unsupported.wait, fetch::BACKOFF_CEILING);
    assert_eq!(unsupported.nudge, None);
}

#[test]
fn a_watch_runs_when_pushed_to_unclaimed_and_not_stopped_for_a_person() {
    let stuck = |why: &str| Link::NeedsSignIn {
        why: why.to_owned(),
        first: First::No,
    };
    let broken = Link::Broken {
        why: "x".to_owned(),
        first: First::No,
    };
    let table = [
        // (running, push, daemon, link, action)
        (
            false,
            Push::Offered,
            Daemon::Absent,
            current(Live::Polling),
            Action::Start,
        ),
        (
            false,
            Push::Offered,
            Daemon::Absent,
            Link::Fresh,
            Action::Start,
        ),
        (
            false,
            Push::Offered,
            Daemon::Absent,
            waiting(),
            Action::Start,
        ),
        (
            false,
            Push::Offered,
            Daemon::Absent,
            syncing_over(current(Live::Pushed)),
            Action::Start,
        ),
        (
            true,
            Push::Offered,
            Daemon::Absent,
            current(Live::Pushed),
            Action::Keep,
        ),
        // Nobody to wait on, or somebody else waiting.
        (
            false,
            Push::Absent,
            Daemon::Absent,
            current(Live::Polling),
            Action::Keep,
        ),
        (
            true,
            Push::Absent,
            Daemon::Absent,
            current(Live::Pushed),
            Action::Stop,
        ),
        (
            false,
            Push::Offered,
            Daemon::Holding,
            current(Live::Polling),
            Action::Keep,
        ),
        (
            true,
            Push::Offered,
            Daemon::Holding,
            current(Live::Pushed),
            Action::Stop,
        ),
        // Only a person clears these.
        (
            true,
            Push::Offered,
            Daemon::Absent,
            stuck("refused"),
            Action::Stop,
        ),
        (
            false,
            Push::Offered,
            Daemon::Absent,
            stuck("refused"),
            Action::Keep,
        ),
        (true, Push::Offered, Daemon::Absent, broken, Action::Stop),
    ];
    for (running, push, daemon, link, action) in table {
        assert_eq!(
            decide(running, push, daemon, &link),
            action,
            "{running} {push:?} {daemon:?} {link:?}"
        );
    }
    // A pass running over a refused account is still a refused account.
    let over = syncing_over(stuck("refused"));
    assert_eq!(
        decide(true, Push::Offered, Daemon::Absent, &over),
        Action::Stop
    );
}

/// Sync pressed during a pass that is not looking at everything is made after it, once, and still
/// looks at everything; during one that is, it is the pass asked for.
#[test]
fn a_sync_pressed_while_a_pass_runs_still_looks_at_everything() {
    let manual = Event::Start(Trigger::Manual);
    let push = Event::Start(Trigger::Push);
    let syncing = syncing_over(current(Live::Pushed));
    let rest = current(Live::Pushed);
    for (look, owed) in [
        (Look::Due, Some(Trigger::Manual)),
        (Look::Everything, Some(Trigger::Push)),
    ] {
        let mut dirty = Dirty::default();
        dirty.began(acct_account(), look);
        dirty.heard(acct_account(), &syncing, &manual);
        dirty.heard(acct_account(), &syncing, &push);
        assert_eq!(
            dirty.settled(acct_account(), &syncing, &rest, &finished()),
            owed
        );
        assert_eq!(
            dirty.settled(acct_account(), &syncing, &rest, &finished()),
            None
        );
    }
}

#[test]
fn a_push_that_finds_a_pass_running_is_owed_a_pass_when_it_finishes() {
    let push = Event::Start(Trigger::Push);
    let syncing = || syncing_over(current(Live::Pushed));
    let mut dirty = Dirty::default();

    // Heard while idle: the link starts a pass for it, nothing is owed.
    dirty.heard(acct_account(), &current(Live::Pushed), &push);
    assert_eq!(
        dirty.settled(
            acct_account(),
            &syncing(),
            &current(Live::Pushed),
            &finished()
        ),
        None
    );

    // Heard while syncing: owed once, and only to a pass that finished.
    dirty.heard(acct_account(), &syncing(), &Event::Start(Trigger::Poll));
    dirty.heard(acct_account(), &syncing(), &push);
    assert_eq!(
        dirty.settled(acct_account(), &syncing(), &syncing(), &Event::Tick),
        None,
        "still running"
    );
    assert_eq!(
        dirty.settled(
            acct_account(),
            &syncing(),
            &current(Live::Pushed),
            &finished()
        ),
        Some(Trigger::Push)
    );
    assert_eq!(
        dirty.settled(
            acct_account(),
            &syncing(),
            &current(Live::Pushed),
            &finished()
        ),
        None,
        "owed once"
    );

    // A pass that failed has its own backoff; one that was cancelled is not restarted.
    for (after, event) in [
        (
            waiting(),
            Event::Failed {
                retry: Retry::Now,
                why: "x".to_owned(),
                pause: Pause::Unreachable,
            },
        ),
        (current(Live::Pushed), Event::Cancel),
    ] {
        dirty.heard(acct_account(), &syncing(), &push);
        assert_eq!(
            dirty.settled(acct_account(), &syncing(), &after, &event),
            None
        );
        assert_eq!(
            dirty.settled(
                acct_account(),
                &syncing(),
                &current(Live::Pushed),
                &finished()
            ),
            None,
            "the debt was cleared with the pass that ended"
        );
    }
}

// --- who schedules ----------------------------------------------------------------------

/// What the scheduler does with each event, by who schedules and what the link is. Beside a
/// watch, the watch answers the timers and the server, and a person still asks; an account that
/// never fetched and a running pass are the window's even beside a watch; without a watch
/// everything runs.
#[test]
fn the_verdict_table() {
    use Verdict::{Defer, Drop, Run};
    type Row = (&'static str, Schedule, Vec<Link>, Vec<Event>, Verdict);
    let cases: Vec<Row> = vec![
        (
            "a watch defers the timers",
            Schedule::Watch,
            vec![current(Live::Polling), waiting()],
            vec![Event::Start(Trigger::Poll), Event::Tick],
            Defer,
        ),
        (
            "a watch drops the server's push",
            Schedule::Watch,
            vec![current(Live::Polling), waiting()],
            vec![Event::Start(Trigger::Push)],
            Drop,
        ),
        (
            "a person still asks beside a watch",
            Schedule::Watch,
            vec![current(Live::Polling), waiting()],
            vec![
                Event::Start(Trigger::Manual),
                Event::Start(Trigger::Due),
                Event::SignedIn,
                Event::Cancel,
                Event::Live(Live::Pushed),
            ],
            Run,
        ),
        (
            "never fetched or mid-pass is the window's beside a watch",
            Schedule::Watch,
            vec![Link::Fresh, syncing_over(current(Live::Polling))],
            vec![
                Event::Start(Trigger::Poll),
                Event::Start(Trigger::Push),
                Event::Tick,
            ],
            Run,
        ),
        (
            "without a watch everything runs",
            Schedule::Window,
            vec![
                current(Live::Polling),
                waiting(),
                Link::Fresh,
                syncing_over(current(Live::Polling)),
            ],
            vec![
                Event::Start(Trigger::Poll),
                Event::Start(Trigger::Push),
                Event::Tick,
                Event::Start(Trigger::Manual),
            ],
            Run,
        ),
    ];
    for (name, schedule, links, events, expected) in &cases {
        for link in links {
            for event in events {
                assert_eq!(
                    verdict(*schedule, link, event),
                    *expected,
                    "{name}: {event:?} on {link:?}"
                );
            }
        }
    }
}

// --- where a link begins ----------------------------------------------------------------

fn every() -> Duration {
    Duration::from_secs(300)
}

/// The account `account` with a pass's stamp in each of `mailboxes`, as of the time beside it.
async fn stamped(store: &Store, account: &AccountId, mailboxes: &[(&str, Timestamp)]) {
    // The stamp belongs to an account the store has, and a mailbox it has a folder for.
    mail_store::testing::add(store, account, "x@example.test").await;
    let paths: Vec<&str> = mailboxes.iter().map(|(path, _)| *path).collect();
    mail_store::testing::folders(store, account, &paths).await;
    let mut write = store.write().await.unwrap();
    for (path, stamp) in mailboxes {
        let mailbox = MailboxRef {
            account: account.clone(),
            path: (*path).to_owned(),
        };
        mail_store::sync::put_cursor(&mut write, &mailbox, &SyncCursor::Pop, *stamp)
            .await
            .unwrap();
    }
    write.commit().await.unwrap();
}

#[tokio::test]
async fn an_account_the_store_knows_nothing_of_begins_fresh() {
    let (_dir, store) = mail_store::testing::open().await;
    assert_eq!(last_synced(&store, &acct_new()).await, None);
    assert_eq!(probe(&store, &acct_new(), at(0)).await, Link::Fresh);
    assert_eq!(Link::Fresh.first(), First::Yes);
}

#[tokio::test]
async fn an_account_with_a_recorded_pass_begins_current_as_of_it() {
    let (_dir, store) = mail_store::testing::open().await;
    let stamp = jiff::civil::date(2026, 10, 1)
        .at(11, 58, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let earlier = jiff::civil::date(2026, 10, 1)
        .at(11, 55, 30, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    // The newest of its mailboxes' stamps, not the first.
    stamped(
        &store,
        &acct_known(),
        &[("INBOX", earlier), ("Sent", stamp)],
    )
    .await;
    assert_eq!(last_synced(&store, &acct_known()).await, Some(stamp));
    assert_eq!(
        probe(&store, &acct_known(), at(0)).await,
        Link::Current {
            at: stamp,
            trouble: vec![],
            live: Live::Polling
        }
    );
    // Another account's stamp is not this one's.
    assert_eq!(probe(&store, &acct_new(), at(0)).await, Link::Fresh);
}

#[test]
fn the_table_of_what_a_link_begins_as() {
    let earlier = at(0) - SignedDuration::from_mins(3);
    let later = at(0) + SignedDuration::from_mins(3);
    let rests = |at| Link::Current {
        at,
        trouble: vec![],
        live: Live::Polling,
    };
    let cases: [(&str, Option<Timestamp>, bool, Link); 5] = [
        ("nothing at all", None, false, Link::Fresh),
        ("mail but no time", None, true, rests(at(0))),
        ("a time", Some(earlier), false, rests(earlier)),
        ("a time and mail", Some(earlier), true, rests(earlier)),
        // A clock that went backwards must not make the account "updated in the future".
        ("a time from the future", Some(later), true, rests(at(0))),
    ];
    for (name, last, mail, expected) in cases {
        assert_eq!(link_for(last, mail, at(0)), expected, "{name}");
    }
}

#[tokio::test]
async fn each_account_it_is_given_gets_one_link() {
    // `initial` makes a link for each account it is given, and it is given the ones with a
    // server (`sync::due::intervals` leaves out the ones that keep mail here), so a local-only
    // account has none.
    let (_dir, store) = mail_store::testing::open().await;
    let links = initial(
        &store,
        &[(acct_new(), every()), (acct_known(), every())],
        at(0),
    )
    .await;
    assert_eq!(
        links.keys().cloned().collect::<Vec<_>>(),
        [acct_new(), acct_known()]
    );
}

/// What happened, the accounts that exist after it, and what the links do about it.
type Case = (&'static str, Vec<(AccountId, Duration)>, Changes);

#[test]
fn the_links_follow_the_accounts_as_they_come_and_go() {
    let known: BTreeSet<AccountId> = [acct_known(), acct_gone()].into();
    let cases: [Case; 4] = [
        (
            "nothing changed",
            vec![(acct_known(), every()), (acct_gone(), every())],
            Changes::default(),
        ),
        (
            "one added",
            vec![
                (acct_known(), every()),
                (acct_gone(), every()),
                (acct_new(), every()),
            ],
            Changes {
                added: vec![acct_new()],
                removed: vec![],
            },
        ),
        (
            "one removed",
            vec![(acct_known(), every())],
            Changes {
                added: vec![],
                removed: vec![acct_gone()],
            },
        ),
        (
            "swapped",
            vec![(acct_known(), every()), (acct_new(), every())],
            Changes {
                added: vec![acct_new()],
                removed: vec![acct_gone()],
            },
        ),
    ];
    for (name, wanted, expected) in cases {
        assert_eq!(reconcile(&known, &wanted), expected, "{name}");
    }
    // A changed interval is not a change of accounts.
    assert_eq!(
        reconcile(
            &known,
            &[
                (acct_known(), Duration::from_secs(60)),
                (acct_gone(), every())
            ]
        ),
        Changes::default()
    );
}

// --- the loop ---------------------------------------------------------------------------

/// A host whose passes end as the test says, and which writes down what it was asked and told.
struct Scripted {
    schedule: Schedule,
    /// How the next pass ends.
    ending: Mutex<Event>,
    passes: Mutex<Vec<AccountId>>,
    changes: Mutex<Vec<Change>>,
    /// What the host's window wants, which each pass is handed ([`Host::wanted`]).
    wanted: Wanted,
    /// The conversations each pass was told were wanted, in the order the passes ran.
    told: Mutex<Vec<Vec<mail_domain::ThreadId>>>,
    /// The host's clock: paused, so the runtime's time and `now` move together.
    clock: Clock,
}

impl Scripted {
    fn ending(event: Event) -> Self {
        Scripted {
            schedule: Schedule::Window,
            ending: Mutex::new(event),
            passes: Mutex::new(Vec::new()),
            changes: Mutex::new(Vec::new()),
            wanted: Wanted::default(),
            told: Mutex::new(Vec::new()),
            clock: Clock::paused(),
        }
    }

    fn runs(&self) -> usize {
        self.passes.lock().unwrap().len()
    }

    fn link(&self, account: &AccountId) -> Option<Link> {
        let changes = self.changes.lock().unwrap();
        changes.iter().rev().find_map(|change| match change {
            Change::Link(one, link) if one == account => Some(link.clone()),
            _ => None,
        })
    }
}

impl Host for Scripted {
    fn clock(&self) -> Clock {
        self.clock.clone()
    }

    fn schedule(&self) -> Schedule {
        self.schedule
    }

    fn daemon(&self) -> Daemon {
        Daemon::Absent
    }

    fn pushers(&self) -> Local<'_, Vec<AccountId>> {
        Box::pin(async { Vec::new() })
    }

    fn folder_in_flight(&self, _: &AccountId) -> bool {
        false
    }

    fn timing(&self) -> Timing {
        // Nothing starts by itself: the test asks.
        Timing {
            beat: Duration::from_secs(3600),
            ..Timing::default()
        }
    }

    fn wanted(&self) -> Wanted {
        self.wanted.clone()
    }

    fn pass(&self, call: PassCall) -> Local<'_, Event> {
        Box::pin(async move {
            self.passes.lock().unwrap().push(call.account.clone());
            self.told.lock().unwrap().push(call.wanted.first());
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the fake server's client may have hung up first"
            )]
            let _ = call.progress.send(Event::Stepped(Step::Flags, None));
            self.ending.lock().unwrap().clone()
        })
    }

    fn listen(&self, _: ListenCall) -> Local<'_, Result<(), Lost>> {
        Box::pin(async {
            Err(Lost {
                retry: Retry::Fatal,
                why: "a test listened".to_owned(),
            })
        })
    }

    fn changed(&self, change: Change) {
        self.changes.lock().unwrap().push(change);
    }
}

/// Poll `holds` until it does, or fail after five seconds of real time. Not of the test's clock:
/// the store answers on a thread of its own, and a paused clock runs on while it is waited for.
async fn eventually(what: &str, holds: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !holds() {
        assert!(std::time::Instant::now() < deadline, "never saw: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn one_account(link: Link) -> BTreeMap<AccountId, Link> {
    BTreeMap::from([(acct_account(), link)])
}

/// A pass is handed what its host's window wants, the same lists the window writes to, and a
/// host with none hands it nothing.
#[tokio::test]
async fn a_pass_is_handed_what_its_hosts_window_wants() {
    let host = Arc::new(Scripted::ending(finished()));
    let thread = mail_domain::ThreadId::from_uuid(uuid::Uuid::from_u128(7));
    host.wanted.ask_first(&[thread]);
    let (_dir, store) = mail_store::testing::open_paused().await;
    let store = Arc::new(store);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let scheduler = Scheduler::new(
        host.clone(),
        store,
        one_account(current(Live::Polling)),
        BTreeMap::from([(acct_account(), every())]),
        tx.clone(),
    );
    let driver = async {
        tx.send(Note::Event(acct_account(), Event::Start(Trigger::Manual)))
            .unwrap();
        eventually("a pass ran", || host.runs() == 1).await;
    };
    tokio::select! {
        _ = scheduler.run(&mut rx) => panic!("the scheduler ended on its own"),
        () = driver => {}
    }
    assert_eq!(*host.told.lock().unwrap(), [vec![thread]]);
}

#[tokio::test]
async fn a_press_runs_one_pass_that_reports_and_ends() {
    let host = Arc::new(Scripted::ending(finished()));
    let (_dir, store) = mail_store::testing::open_paused().await;
    let store = Arc::new(store);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let scheduler = Scheduler::new(
        host.clone(),
        store,
        one_account(current(Live::Polling)),
        BTreeMap::from([(acct_account(), every())]),
        tx.clone(),
    );
    let driver = async {
        tx.send(Note::Event(acct_account(), Event::Start(Trigger::Manual)))
            .unwrap();
        eventually("a link settled current after a pass", || {
            host.runs() == 1 && matches!(host.link(&acct_account()), Some(Link::Current { .. }))
        })
        .await;
    };
    tokio::select! {
        _ = scheduler.run(&mut rx) => panic!("the scheduler ended on its own"),
        () = driver => {}
    }
    let seen = host.changes.lock().unwrap();
    let began = seen
        .iter()
        .position(|change| matches!(change, Change::Link(_, link) if link.is_busy()));
    assert!(began.is_some(), "the pass was never seen running: {seen:?}");
}

#[tokio::test]
async fn a_start_while_a_pass_runs_is_not_a_second_pass() {
    let host = Arc::new(Scripted::ending(finished()));
    let (_dir, store) = mail_store::testing::open_paused().await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let scheduler = Scheduler::new(
        host.clone(),
        Arc::new(store),
        one_account(current(Live::Polling)),
        BTreeMap::from([(acct_account(), every())]),
        tx.clone(),
    );
    let driver = async {
        // Both are in the inbox before the scheduler has run the first.
        for _ in 0..2 {
            tx.send(Note::Event(acct_account(), Event::Start(Trigger::Manual)))
                .unwrap();
        }
        eventually("the pass ended", || {
            matches!(host.link(&acct_account()), Some(Link::Current { .. }))
        })
        .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    tokio::select! {
        _ = scheduler.run(&mut rx) => panic!("the scheduler ended on its own"),
        () = driver => {}
    }
    assert_eq!(host.runs(), 1);
}

#[tokio::test]
async fn beside_a_watch_only_a_person_starts_a_pass() {
    let host = Arc::new(Scripted {
        schedule: Schedule::Watch,
        ..Scripted::ending(finished())
    });
    let (_dir, store) = mail_store::testing::open_paused().await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let scheduler = Scheduler::new(
        host.clone(),
        Arc::new(store),
        one_account(current(Live::Polling)),
        BTreeMap::from([(acct_account(), every())]),
        tx.clone(),
    );
    let driver = async {
        tx.send(Note::Event(acct_account(), Event::Start(Trigger::Poll)))
            .unwrap();
        tx.send(Note::Event(acct_account(), Event::Start(Trigger::Push)))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(host.runs(), 0, "a second fetcher");
        tx.send(Note::Event(acct_account(), Event::Start(Trigger::Manual)))
            .unwrap();
        eventually("the person's pass", || host.runs() == 1).await;
    };
    tokio::select! {
        _ = scheduler.run(&mut rx) => panic!("the scheduler ended on its own"),
        () = driver => {}
    }
}

/// An account checked manually: the first pass every account is given, and any timer, start
/// nothing; a person's Sync does.
#[tokio::test]
async fn an_account_checked_manually_passes_only_when_asked() {
    let host = Arc::new(Scripted::ending(finished()));
    let (_dir, store) = mail_store::testing::open_paused().await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let scheduler = Scheduler::new(
        host.clone(),
        Arc::new(store),
        BTreeMap::new(),
        BTreeMap::new(),
        tx.clone(),
    );
    let driver = async {
        tx.send(Note::Accounts(vec![(acct_account(), MANUALLY)]))
            .unwrap();
        tx.send(Note::Event(acct_account(), Event::Start(Trigger::Poll)))
            .unwrap();
        tx.send(Note::Event(acct_account(), Event::Tick)).unwrap();
        tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
        assert_eq!(host.runs(), 0, "a timed pass");
        tx.send(Note::Event(acct_account(), Event::Start(Trigger::Manual)))
            .unwrap();
        eventually("the person's pass", || host.runs() == 1).await;
        tokio::time::sleep(Duration::from_secs(7 * 24 * 3600)).await;
        assert_eq!(host.runs(), 1, "a timer after the person's pass");
    };
    tokio::select! {
        _ = scheduler.run(&mut rx) => panic!("the scheduler ended on its own"),
        () = driver => {}
    }
}

#[tokio::test]
async fn the_accounts_that_come_and_go_get_and_lose_their_link() {
    let host = Arc::new(Scripted::ending(finished()));
    let (_dir, store) = mail_store::testing::open_paused().await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let scheduler = Scheduler::new(
        host.clone(),
        Arc::new(store),
        one_account(current(Live::Polling)),
        BTreeMap::from([(acct_account(), every())]),
        tx.clone(),
    );
    let driver = async {
        tx.send(Note::Accounts(vec![(acct_new(), every())]))
            .unwrap();
        eventually("the new account fetched, the old one gone", || {
            host.changes
                .lock()
                .unwrap()
                .contains(&Change::Gone(acct_account()))
                && matches!(host.link(&acct_new()), Some(Link::Current { .. }))
        })
        .await;
    };
    tokio::select! {
        _ = scheduler.run(&mut rx) => panic!("the scheduler ended on its own"),
        () = driver => {}
    }
    assert_eq!(*host.passes.lock().unwrap(), [acct_new()]);
}

#[tokio::test]
async fn a_run_that_never_ends_idles_once_every_account_is_refused() {
    // The watch a service runs: nothing to fetch is not an exit (which would be started again),
    // and the refused account is asked of once, not on every turn.
    let refused = Event::Failed {
        retry: Retry::NeedsReauth,
        why: "no credential stored".to_owned(),
        pause: Pause::ServerBusy { said: None },
    };
    let host = Arc::new(Scripted::ending(refused));
    let (_dir, store) = mail_store::testing::open().await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let scheduler = Scheduler::new(
        host.clone(),
        Arc::new(store),
        BTreeMap::new(),
        BTreeMap::new(),
        tx.clone(),
    );
    tx.send(Note::Accounts(vec![(acct_account(), every())]))
        .unwrap();
    let ran = tokio::time::timeout(Duration::from_millis(300), scheduler.run(&mut rx)).await;
    assert!(ran.is_err(), "the run ended with nothing left to fetch");
    assert_eq!(host.runs(), 1, "a refused account is not tried again");
}

/// A host on the system's clock. The store answers on a thread of its own, which a paused clock
/// does not wait for, so what is due by the store is told in real time.
fn in_real_time() -> Arc<Scripted> {
    Arc::new(Scripted {
        clock: Clock::system(),
        ..Scripted::ending(finished())
    })
}

/// However an account is checked, what it has queued is asked for when it is due and not before,
/// once: queued before the scheduler began, or while it runs.
#[tokio::test]
async fn what_comes_due_is_asked_for_then_however_the_account_is_checked() {
    let soon = SignedDuration::from_millis(400);
    for interval in [Duration::from_secs(24 * 3600), MANUALLY] {
        let host = in_real_time();
        let (_dir, store) = mail_store::testing::open().await;
        let store = Arc::new(store);
        add(&store, &acct_account(), "me@example.test").await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let first = host.clock.now() + soon;
        queue_until(&store, &acct_account(), first).await;
        let scheduler = Scheduler::new(
            host.clone(),
            store.clone(),
            one_account(current(Live::Polling)),
            BTreeMap::from([(acct_account(), interval)]),
            tx.clone(),
        );
        let driver = async {
            eventually("the first asked for", || host.runs() == 1).await;
            assert!(host.clock.now() >= first, "early: {interval:?}");
            let second = host.clock.now() + soon;
            queue_until(&store, &acct_account(), second).await;
            eventually("one queued while it ran", || host.runs() == 2).await;
            assert!(host.clock.now() >= second, "early: {interval:?}");
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(host.runs(), 2, "asked for again: {interval:?}");
        };
        tokio::select! {
            _ = scheduler.run(&mut rx) => panic!("the scheduler ended on its own"),
            () = driver => {}
        }
    }
}

/// An account checked only by hand is given no first pass, so what was already due when the
/// scheduler began, as after a night with mailo closed, is asked for by itself.
#[tokio::test]
async fn what_was_due_before_an_account_checked_manually_was_seen_leaves_at_once() {
    let host = in_real_time();
    let (_dir, store) = mail_store::testing::open().await;
    add(&store, &acct_account(), "me@example.test").await;
    let night = host.clock.now() - SignedDuration::from_hours(8);
    queue_until(&store, &acct_account(), night).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let scheduler = Scheduler::new(
        host.clone(),
        Arc::new(store),
        BTreeMap::new(),
        BTreeMap::new(),
        tx.clone(),
    );
    let driver = async {
        tx.send(Note::Accounts(vec![(acct_account(), MANUALLY)]))
            .unwrap();
        eventually("its pass", || host.runs() == 1).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(host.runs(), 1, "asked for again and again");
    };
    tokio::select! {
        _ = scheduler.run(&mut rx) => panic!("the scheduler ended on its own"),
        () = driver => {}
    }
}
