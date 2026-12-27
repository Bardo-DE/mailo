//! The effect runner in the running window: a pass is asked for, runs off the thread that draws,
//! reports where it is, and ends; the link in between is what the list reads. The passes here
//! are the test's own, held shut until it lets them go, so that "running" can be looked at.

use crate::ui::app::App;
use crate::ui::fixtures::{
    Seen, WAIT_BOUND, click, dispatching, empty, fetched_inbox, rebuild_settled, settle_quiet,
    settle_until,
};
use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use mail_core::client::testing::core::fetch::{Count, Event, First, Link, Step, Trigger};
use mail_core::client::testing::core::sync::report::{AccountReport, Counts, PassEnd, Progress};
use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_ui_kit::fetching::{Fetching, Passer};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use ui_components::motion::detail::operation::Operation;

pub(super) fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000c9"))
}

/// A store with one IMAP account. With `fetched`, an earlier pass is on record for it.
pub(super) async fn account(fetched: bool) -> (Arc<Store>, tempfile::TempDir) {
    let (store, dir) = empty().await;
    let manual = presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.nowhere.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let preset = presets::manual("me@nowhere.example", &manual, jiff::Timestamp::now());
    seed::add_planned(
        &store,
        &acct_account(),
        &preset.plan,
        Some(&preset.expected_caps),
    )
    .await;
    if fetched {
        fetched_inbox(&store, &acct_account()).await;
    }
    (store, dir)
}

/// How a held pass ends once it is let go.
pub(super) type Ending = fn() -> PassEnd;

/// What a test's pass does when it is run: say where it is, wait to be let go, then end as told.
#[derive(Clone)]
pub(super) struct Script {
    pub(super) runs: Arc<AtomicUsize>,
    /// Lets the next waiting pass finish with this end.
    pub(super) release: Arc<Mutex<mpsc::UnboundedSender<Ending>>>,
}

pub(super) fn finished() -> PassEnd {
    PassEnd::Finished(AccountReport {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
        counts: Counts::default(),
        trouble: vec![],
    })
}

pub(super) fn refused() -> PassEnd {
    PassEnd::Failed {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
        retry: Retry::NeedsReauth,
        error: std::sync::Arc::new(
            mail_core::client::testing::core::sync::PassError::KeyringUnreachable {
                why: "the server refused the password",
            },
        ),
        pause: mail_core::client::testing::core::fetch::Pause::ServerBusy { said: None },
        offer: None,
    }
}

pub(super) fn unreachable() -> PassEnd {
    PassEnd::Failed {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
        retry: Retry::After(Duration::from_secs(5)),
        error: std::sync::Arc::new(
            mail_core::client::testing::core::sync::PassError::KeyringUnreachable {
                why: "cannot connect",
            },
        ),
        pause: mail_core::client::testing::core::fetch::Pause::Unreachable,
        offer: None,
    }
}

pub(super) fn passer() -> (Passer, Script) {
    let runs = Arc::new(AtomicUsize::new(0));
    let (release, waiting) = mpsc::unbounded_channel::<Ending>();
    let waiting = Arc::new(tokio::sync::Mutex::new(waiting));
    let counted = runs.clone();
    let passer = Passer(Arc::new(move |_store, _now, account, hooks| {
        counted.fetch_add(1, Ordering::SeqCst);
        let say = hooks
            .progress
            .expect("a pass is given somewhere to say where it is");
        say(
            account,
            Progress::Headers {
                mailbox: "INBOX".to_owned(),
                done: 3,
                of: Some(10),
            },
        );
        let waiting = waiting.clone();
        Box::pin(async move {
            match waiting.lock().await.recv().await {
                Some(end) => Ok(vec![end()]),
                None => Err("never let go".to_owned()),
            }
        })
    }));
    let script = Script {
        runs,
        release: Arc::new(Mutex::new(release)),
    };
    (passer, script)
}

/// What asked for the Add Account window, which a test's window cannot open.
#[derive(Clone, Default)]
pub(super) struct Asked(pub Arc<Mutex<Vec<crate::ui::add_account::Ask>>>);

impl crate::ui::add_account::OpenAddAccount for Asked {
    fn open(&self, ask: crate::ui::add_account::Ask) {
        self.0.lock().unwrap().push(ask);
    }
}

/// No watch, and no first fetch of the window's own: on a busy machine it would come in the middle
/// of a test, which starts each pass it means to have.
pub(super) fn left_alone() -> mail_ui_kit::fetching::live::Listener {
    mail_ui_kit::fetching::live::Listener {
        beat: Duration::from_secs(3600),
        ..Default::default()
    }
}

pub(super) async fn window(store: Arc<Store>, passer: Passer) -> (VirtualDom, Seen) {
    dispatching();
    let asked = Asked::default();
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(passer)
        .with_root_context(left_alone())
        .with_root_context(crate::ui::add_account::AddAccountWindows(Arc::new(
            asked.clone(),
        )))
        .with_root_context(asked);
    let seen = rebuild_settled(&mut dom).await;
    (dom, seen)
}

pub(super) fn fetching(dom: &VirtualDom) -> Fetching {
    dom.in_scope(crate::ui::fixtures::opened(), consume_context::<Fetching>)
}

pub(super) fn link(dom: &VirtualDom) -> Link {
    dom.in_scope(crate::ui::fixtures::opened(), || {
        fetching(dom).link(acct_account())
    })
    .expect("the account has a link")
}

fn is_running(dom: &VirtualDom) -> bool {
    dom.in_scope(crate::ui::fixtures::opened(), || {
        matches!(
            fetching(dom).operation(&acct_account()),
            Some(Operation::Running(_))
        )
    })
}

#[tokio::test]
async fn pressing_sync_runs_one_pass_that_reports_and_ends() {
    let (store, _dir) = account(true).await;
    let (passer, script) = passer();
    let (mut dom, seen) = window(store, passer).await;
    assert!(
        matches!(link(&dom), Link::Current { .. }),
        "{:?}",
        link(&dom)
    );
    assert_eq!(
        script.runs.load(Ordering::SeqCst),
        0,
        "nothing ran before it was asked"
    );

    click(
        &mut dom,
        seen.one("aria-label", mail_ui_model::copy::aria::SYNC_NOW),
    );
    settle_quiet(&mut dom).await;
    assert_eq!(script.runs.load(Ordering::SeqCst), 1);
    match link(&dom) {
        Link::Syncing {
            first: First::No,
            step: Step::Headers { mailbox },
            count: Some(Count { done: 3, of: 10 }),
            ..
        } => assert_eq!(mailbox, "INBOX"),
        other => panic!("the pass's progress did not reach the link: {other:?}"),
    }
    assert!(is_running(&dom), "no spinner while a pass runs");
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("Downloading 3 of 10"),
        "the list does not say what the pass says: {page}"
    );

    // A second press is the same request: nothing new starts.
    click(
        &mut dom,
        seen.one("aria-label", mail_ui_model::copy::aria::SYNC_NOW),
    );
    settle_quiet(&mut dom).await;
    assert_eq!(
        script.runs.load(Ordering::SeqCst),
        1,
        "two passes on one account"
    );

    script.release.lock().unwrap().send(finished).unwrap();
    settle_quiet(&mut dom).await;
    assert!(
        matches!(link(&dom), Link::Current { .. }),
        "{:?}",
        link(&dom)
    );
    assert!(!is_running(&dom), "the spinner outlived the pass");
    assert_eq!(script.runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_refused_sign_in_stops_that_account_until_it_is_signed_in_again() {
    let (store, _dir) = account(true).await;
    let (passer, script) = passer();
    let (mut dom, _seen) = window(store, passer).await;
    let fetching = fetching(&dom);
    fetching.sync_all(Trigger::Manual);
    settle_quiet(&mut dom).await;
    script.release.lock().unwrap().send(refused).unwrap();
    settle_quiet(&mut dom).await;
    assert!(
        matches!(link(&dom), Link::NeedsSignIn { .. }),
        "{:?}",
        link(&dom)
    );
    assert!(!is_running(&dom));

    // Neither a timer nor a person pressing Sync knocks on a server that has said no.
    for trigger in [Trigger::Poll, Trigger::Push, Trigger::Manual, Trigger::Due] {
        fetching.sync_all(trigger);
    }
    fetching.send(acct_account(), Event::Tick);
    settle_quiet(&mut dom).await;
    assert_eq!(
        script.runs.load(Ordering::SeqCst),
        1,
        "it tried a refused credential again"
    );

    fetching.signed_in(acct_account());
    settle_quiet(&mut dom).await;
    assert_eq!(
        script.runs.load(Ordering::SeqCst),
        2,
        "signing in did not start a pass"
    );
    script.release.lock().unwrap().send(finished).unwrap();
    settle_quiet(&mut dom).await;
    assert!(
        matches!(link(&dom), Link::Current { .. }),
        "{:?}",
        link(&dom)
    );
}

#[tokio::test]
async fn a_first_pass_that_fails_is_still_the_first_when_it_is_tried_again() {
    let (store, _dir) = account(false).await;
    let (passer, script) = passer();
    let (mut dom, _seen) = window(store, passer).await;
    assert_eq!(link(&dom), Link::Fresh);
    let fetching = fetching(&dom);
    fetching.sync_all(Trigger::Manual);
    settle_quiet(&mut dom).await;
    assert!(matches!(
        link(&dom),
        Link::Syncing {
            first: First::Yes,
            ..
        }
    ));
    script.release.lock().unwrap().send(unreachable).unwrap();
    settle_quiet(&mut dom).await;
    assert!(
        matches!(
            link(&dom),
            Link::Waiting {
                first: First::Yes,
                ..
            }
        ),
        "{:?}",
        link(&dom)
    );

    fetching.sync_all(Trigger::Manual);
    settle_quiet(&mut dom).await;
    assert!(
        matches!(
            link(&dom),
            Link::Syncing {
                first: First::Yes,
                ..
            }
        ),
        "the retry forgot nothing had ever been fetched: {:?}",
        link(&dom)
    );
    assert_eq!(script.runs.load(Ordering::SeqCst), 2);
}

/// Just the fetching.
#[component]
fn Probe() -> Element {
    // As `App` does: a client that reads here acts on what was committed from the first frame.
    use_hook(mail_ui_kit::live::moved_peek);
    mail_ui_kit::fetching::use_fetching();
    rsx! {}
}

#[tokio::test]
async fn the_accounts_that_come_and_go_get_and_lose_their_link() {
    fn acct_later() -> AccountId {
        account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000ca"))
    }
    let (store, _dir) = account(true).await;
    let (passer, script) = passer();
    dispatching();
    let mut dom = VirtualDom::new(Probe)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(passer)
        .with_root_context(left_alone());
    crate::ui::fixtures::rebuild_settled(&mut dom).await;
    settle_quiet(&mut dom).await;
    // `Probe` is the root: it holds the fetching itself, there is no window under it.
    let link_of = |dom: &VirtualDom, account: AccountId| {
        dom.in_scope(ScopeId::APP, || consume_context::<Fetching>().link(account))
    };
    assert!(matches!(
        link_of(&dom, acct_account()),
        Some(Link::Current { .. })
    ));

    // A new account is fetched at once, from nothing: it is the first pass.
    let manual = presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.other.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.other.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let preset = presets::manual("two@other.example", &manual, jiff::Timestamp::now());
    seed::add_planned(
        &store,
        &acct_later(),
        &preset.plan,
        Some(&preset.expected_caps),
    )
    .await;
    // What the store announces reaches the window through the client's own task, which a loaded
    // machine may run after the dom has been quiet a while: so what is waited for is named.
    let (quiet, bound) = (Duration::from_millis(20), WAIT_BOUND);
    settle_until(&mut dom, &mut Seen::default(), quiet, bound, |dom| {
        // The link says so a moment before the pass's own task has begun.
        matches!(link_of(dom, acct_later()), Some(Link::Syncing { .. }))
            && script.runs.load(Ordering::SeqCst) > 0
    })
    .await;
    let added = link_of(&dom, acct_later());
    assert!(
        matches!(
            added,
            Some(Link::Syncing {
                first: First::Yes,
                ..
            })
        ),
        "{added:?}"
    );
    assert_eq!(
        script.runs.load(Ordering::SeqCst),
        1,
        "only the new account ran"
    );

    // Gone: its link goes, and the pass it was running is cancelled and forgotten.
    seed::delete_account_row(&store, &acct_later()).await;
    settle_until(&mut dom, &mut Seen::default(), quiet, bound, |dom| {
        link_of(dom, acct_later()).is_none()
    })
    .await;
    assert!(
        matches!(link_of(&dom, acct_account()), Some(Link::Current { .. })),
        "the other account is untouched"
    );
}

/// What a test's window was told to say aloud.
#[derive(Default)]
struct Recorder(Mutex<Vec<mail_logic::notify::Notification>>);

impl mail_logic::notify::Notifier for Recorder {
    fn show(&self, notification: &mail_logic::notify::Notification) {
        self.0.lock().unwrap().push(notification.clone());
    }
}

/// A message in the inbox that arrived a minute from now.
async fn arrived(store: &Store) -> MessageId {
    let account = acct_account();
    let id = MessageId::generate();
    let message = Message {
        id,
        thread: ThreadId::generate(),
        account: account.clone(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("new@example.test").unwrap()),
        date: jiff::Timestamp::now() + jiff::SignedDuration::from_mins(1),
        from: Some(Address {
            name: Some("Bea".to_owned()),
            email: "bea@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "Lunch?".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: None,
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::write::apply(
            &mut write,
            &account,
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::MessageUpsert(Box::new(message))],
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
    });
    id
}

/// A pass that says the message `id`, stored before it ran, arrived.
fn arriving(id: MessageId) -> Passer {
    Passer(Arc::new(move |_store, _started, account, _hooks| {
        Box::pin(async move {
            Ok(vec![PassEnd::Finished(AccountReport {
                account,
                address: "me@nowhere.example".to_owned(),
                counts: Counts {
                    arrived: vec![id],
                    ..Counts::default()
                },
                trouble: vec![],
            })])
        })
    }))
}

/// New mail a pass of the window's own fetched is said aloud, as `mailo watch` says it, and not
/// once notifications are turned off, which counts from the next pass without a restart.
#[tokio::test]
async fn new_mail_the_window_fetched_is_announced_while_notifications_are_on() {
    for on in [true, false] {
        let (store, _dir) = account(true).await;
        let recorder = Arc::new(Recorder::default());
        dispatching();
        let mut dom = VirtualDom::new(App)
            .with_root_context(crate::ui::fixtures::client(&store))
            .with_root_context(arriving(arrived(&store).await))
            .with_root_context(left_alone())
            .with_root_context(mail_ui_kit::notices::Notices(recorder.clone()));
        let seen = rebuild_settled(&mut dom).await;
        if !on {
            dom.in_scope(crate::ui::fixtures::opened(), || {
                mail_ui_kit::prefs::change(|settings| {
                    settings.notifications.new_mail = mail_ui_model::settings::NewMail::Off;
                })
            })
            .unwrap();
            // The window hands the setting to the client's fetch when it renders again.
            settle_quiet(&mut dom).await;
        }
        click(
            &mut dom,
            seen.one("aria-label", mail_ui_model::copy::aria::SYNC_NOW),
        );
        settle_quiet(&mut dom).await;
        if on {
            // The pass runs on a task of its own, which a quiet window may still be ahead of.
            settle_until(
                &mut dom,
                &mut Seen::default(),
                std::time::Duration::from_millis(20),
                WAIT_BOUND,
                |_| !recorder.0.lock().unwrap().is_empty(),
            )
            .await;
        }
        let said = recorder.0.lock().unwrap().clone();
        if on {
            assert_eq!(said.len(), 1, "{said:?}");
            assert_eq!(said[0].summary, "Bea");
            assert_eq!(said[0].body, "Lunch?");
        } else {
            assert!(said.is_empty(), "{said:?}");
        }
    }
}
