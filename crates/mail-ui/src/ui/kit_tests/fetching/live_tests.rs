//! The live watch in the running window, with a watch of the test's own and passes held shut
//! until it lets them go, as `fetching/tests.rs` does for the passes alone.

use crate::ui::fixtures::settle_quiet;
use crate::ui::fixtures::{dispatching, empty, fetched_inbox};
use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use mail_core::client::schedule::Daemon;
use mail_core::client::testing::core::fetch::{Link, Live, Pause, Trigger};
use mail_core::client::testing::core::schedule::Heard;
use mail_core::client::testing::core::sync::report::{AccountReport, Counts, PassEnd};
use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::schedule::Lost;
use mail_ui_kit::fetching::live::Listener;
use mail_ui_kit::fetching::{Fetching, Passer};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;

fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000e9"))
}

// --- the window -------------------------------------------------------------------------

/// A store with one IMAP account that has been fetched before.
async fn account() -> (Arc<Store>, tempfile::TempDir) {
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
    fetched_inbox(&store, &acct_account()).await;
    (store, dir)
}

type Ending = fn() -> PassEnd;

fn ended() -> PassEnd {
    PassEnd::Finished(AccountReport {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
        counts: Counts::default(),
        trouble: vec![],
    })
}

fn refused() -> PassEnd {
    PassEnd::Failed {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
        retry: Retry::NeedsReauth,
        error: std::sync::Arc::new(
            mail_core::client::testing::core::sync::PassError::KeyringUnreachable {
                why: "the server refused the password",
            },
        ),
        pause: Pause::ServerBusy { said: None },
        offer: None,
    }
}

fn unreachable() -> PassEnd {
    PassEnd::Failed {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
        retry: Retry::After(Duration::from_secs(5)),
        error: std::sync::Arc::new(
            mail_core::client::testing::core::sync::PassError::KeyringUnreachable {
                why: "cannot connect",
            },
        ),
        pause: Pause::Unreachable,
        offer: None,
    }
}

/// What the test's watch does next.
enum Then {
    Hear(Heard),
    Lose(Retry),
}

/// The test's passes and watch, and what it can see of them.
#[derive(Clone, Default)]
struct Script {
    runs: Arc<AtomicUsize>,
    /// Watches begun, and watches running now.
    starts: Arc<AtomicUsize>,
    alive: Arc<AtomicUsize>,
    then: Arc<Mutex<VecDeque<Then>>>,
    daemon: Arc<AtomicBool>,
    release: Arc<Mutex<Option<mpsc::UnboundedSender<Ending>>>>,
}

impl Script {
    fn passer(&self) -> Passer {
        let (release, waiting) = mpsc::unbounded_channel::<Ending>();
        *self.release.lock().unwrap() = Some(release);
        let waiting = Arc::new(tokio::sync::Mutex::new(waiting));
        let runs = self.runs.clone();
        Passer(Arc::new(move |_store, _now, _account, _hooks| {
            runs.fetch_add(1, Ordering::SeqCst);
            let waiting = waiting.clone();
            Box::pin(async move {
                match waiting.lock().await.recv().await {
                    Some(end) => Ok(vec![end()]),
                    None => Err("never let go".to_owned()),
                }
            })
        }))
    }

    fn listener(&self) -> Listener {
        let (starts, alive, then) = (self.starts.clone(), self.alive.clone(), self.then.clone());
        let daemon = self.daemon.clone();
        Listener {
            listen: Arc::new(move |_store, _account, stop, hold, heard| {
                starts.fetch_add(1, Ordering::SeqCst);
                alive.fetch_add(1, Ordering::SeqCst);
                let (alive, then) = (alive.clone(), then.clone());
                Box::pin(async move {
                    // Kept while the watch runs, as a real one keeps it.
                    let _hold = hold;
                    loop {
                        if stop.is_cancelled() {
                            alive.fetch_sub(1, Ordering::SeqCst);
                            return Ok(());
                        }
                        let next = then.lock().unwrap().pop_front();
                        match next {
                            Some(Then::Hear(said)) => heard(said),
                            Some(Then::Lose(retry)) => {
                                alive.fetch_sub(1, Ordering::SeqCst);
                                return Err(Lost {
                                    retry,
                                    why: "the connection dropped".to_owned(),
                                });
                            }
                            None => {}
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
            }),
            pushers: Arc::new(|_, _| Box::pin(std::future::ready(vec![acct_account()]))),
            daemon: Arc::new(move || {
                if daemon.load(Ordering::SeqCst) {
                    Daemon::Holding
                } else {
                    Daemon::Absent
                }
            }),
            first: Duration::ZERO,
            // The passes are the test's to start, however long the machine takes over it.
            beat: Duration::from_secs(3600),
            retry: Duration::from_millis(20),
        }
    }

    fn say(&self, then: Then) {
        self.then.lock().unwrap().push_back(then);
    }

    fn let_go(&self, end: Ending) {
        self.release
            .lock()
            .unwrap()
            .as_ref()
            .expect("a passer was made")
            .send(end)
            .unwrap();
    }

    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }

    fn alive(&self) -> usize {
        self.alive.load(Ordering::SeqCst)
    }

    fn starts(&self) -> usize {
        self.starts.load(Ordering::SeqCst)
    }
}

/// Just the fetching.
#[component]
fn Probe() -> Element {
    // As `App` does: a client that reads here acts on what was committed from the first frame.
    use_hook(mail_ui_kit::live::moved_peek);
    mail_ui_kit::fetching::use_fetching();
    rsx! {}
}

async fn window(store: Arc<Store>, script: &Script) -> VirtualDom {
    dispatching();
    let mut dom = VirtualDom::new(Probe)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(script.passer())
        .with_root_context(script.listener());
    crate::ui::fixtures::rebuild_settled(&mut dom).await;
    dom
}

/// Settle until `holds`: a watch and its reconnects run on threads and timers the window does not
/// wait for. The bound is only what tells a hang from a busy machine.
async fn eventually(dom: &mut VirtualDom, what: &str, holds: impl Fn(&VirtualDom) -> bool) {
    let started = std::time::Instant::now();
    loop {
        settle_quiet(dom).await;
        if holds(dom) {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "never: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn fetching(dom: &VirtualDom) -> Fetching {
    dom.in_scope(ScopeId::APP, consume_context::<Fetching>)
}

fn link(dom: &VirtualDom) -> Link {
    dom.in_scope(ScopeId::APP, || fetching(dom).link(acct_account()))
        .expect("the account has a link")
}

fn moved(dom: &VirtualDom) -> u64 {
    dom.in_scope(ScopeId::APP, mail_ui_kit::live::moved_peek)
}

fn is_live(dom: &VirtualDom) -> bool {
    matches!(
        link(dom),
        Link::Current {
            live: Live::Pushed,
            ..
        }
    )
}

fn is_polling(dom: &VirtualDom) -> bool {
    matches!(
        link(dom),
        Link::Current {
            live: Live::Polling,
            ..
        }
    )
}

#[tokio::test]
async fn an_established_watch_makes_the_account_live_and_a_lost_one_puts_it_back_on_the_timer() {
    let (store, _dir) = account().await;
    let script = Script::default();
    let mut dom = window(store, &script).await;
    eventually(&mut dom, "the watch began", |_| script.starts() == 1).await;
    assert!(is_polling(&dom), "not live until the watch says so");

    script.say(Then::Hear(Heard::Established));
    eventually(&mut dom, "live", is_live).await;

    // Lost: back to polling at once, then a new connection after the backoff, and live again.
    script.say(Then::Lose(Retry::Now));
    script.say(Then::Hear(Heard::Established));
    eventually(&mut dom, "reconnected", |_| script.starts() == 2).await;
    eventually(&mut dom, "live again", is_live).await;
    assert_eq!(script.runs(), 0, "a watch is not a pass");
}

#[tokio::test]
async fn mail_heard_starts_a_pass_and_one_heard_during_it_starts_another_after() {
    let (store, _dir) = account().await;
    let script = Script::default();
    let mut dom = window(store, &script).await;
    eventually(&mut dom, "the watch began", |_| script.starts() == 1).await;
    script.say(Then::Hear(Heard::Established));
    eventually(&mut dom, "live", is_live).await;

    script.say(Then::Hear(Heard::Mail));
    eventually(&mut dom, "a pass for the push", |_| script.runs() == 1).await;
    assert!(link(&dom).is_busy());

    // More mail while it runs: the link ignores the start, and it is not lost.
    script.say(Then::Hear(Heard::Mail));
    settle_quiet(&mut dom).await;
    assert_eq!(script.runs(), 1, "two passes on one account");

    script.let_go(ended);
    eventually(&mut dom, "the owed pass", |_| script.runs() == 2).await;
    script.let_go(ended);
    eventually(&mut dom, "current again", |dom| !link(dom).is_busy()).await;
    assert_eq!(script.runs(), 2, "owed once, not for ever");
    assert!(is_live(&dom), "the watch's word survived the passes");
}

#[tokio::test]
async fn the_watch_stops_when_the_sign_in_is_refused_and_resumes_when_it_is_replaced() {
    let (store, _dir) = account().await;
    let script = Script::default();
    let mut dom = window(store, &script).await;
    eventually(&mut dom, "the watch began", |_| script.alive() == 1).await;

    fetching(&dom).sync_all(Trigger::Manual);
    eventually(&mut dom, "a pass", |_| script.runs() == 1).await;
    script.let_go(refused);
    eventually(&mut dom, "needs sign-in", |dom| {
        matches!(link(dom), Link::NeedsSignIn { .. })
    })
    .await;
    eventually(&mut dom, "the watch stopped", |_| script.alive() == 0).await;
    let begun = script.starts();

    fetching(&dom).signed_in(acct_account());
    eventually(&mut dom, "a pass", |_| script.runs() == 2).await;
    script.let_go(ended);
    eventually(&mut dom, "the watch resumed on a current link", |dom| {
        script.alive() == 1
            && script.starts() == begun + 1
            && matches!(link(dom), Link::Current { .. })
    })
    .await;
}

#[tokio::test]
async fn a_daemon_holding_the_account_means_the_window_does_not_watch() {
    let (store, _dir) = account().await;
    let script = Script::default();
    script.daemon.store(true, Ordering::SeqCst);
    let mut dom = window(store, &script).await;
    settle_quiet(&mut dom).await;
    fetching(&dom).sync_all(Trigger::Manual);
    eventually(&mut dom, "a pass", |_| script.runs() == 1).await;
    script.let_go(ended);
    eventually(&mut dom, "current", is_polling).await;
    assert_eq!(script.starts(), 0, "two watchers on one account");
    assert!(is_polling(&dom), "it polls like an account with no push");
}

#[tokio::test]
async fn a_pass_that_could_not_run_does_not_redraw_the_window() {
    let (store, _dir) = account().await;
    let script = Script::default();
    let mut dom = window(store, &script).await;
    settle_quiet(&mut dom).await;
    let before = moved(&dom);

    fetching(&dom).sync_all(Trigger::Manual);
    eventually(&mut dom, "a pass", |_| script.runs() == 1).await;
    script.let_go(unreachable);
    eventually(&mut dom, "waiting", |dom| {
        matches!(link(dom), Link::Waiting { .. })
    })
    .await;
    assert_eq!(moved(&dom), before, "an empty failed pass was read again");
}
