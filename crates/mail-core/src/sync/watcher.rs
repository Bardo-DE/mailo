//! `mailo watch`: the scheduler the window runs, with its passes announced as they end.
//!
//! The loop is `crate::schedule`'s, so a watch and a window fetch the same way: a link per
//! account, a pass at each account's interval, a connection held to hear the server push where it
//! can, a backoff after a failure, and no pass at all for an account whose credential the server
//! refused. What this adds is what a watch is for. Each pass that ends is handed to the caller
//! ([`Watched`]), what it fetched is announced ([`told`]).

use super::report::{AccountReport, Hooks, PassEnd, Progress, Watched, outcome};
use super::{Announce, live};
use crate::error::{CoreError, Logged};
use crate::fetch::Event;
use crate::mail::{Clock, Mail, SyncOps};
use crate::runtime::wanted::Wanted;
use crate::schedule::{Change, Host, ListenCall, Local, Note, PassCall, Scheduler};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_logic::junk::Policy;
use mail_logic::notify::{Notifier, Whom};
use mail_logic::schedule::{Daemon, Lost, Schedule};
use mail_store::Store;
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

/// What a watch's scheduler listens on to hear that the accounts may have changed: it moves once
/// for each change.
pub type Accounts = watch::Receiver<u64>;

/// Announce what `report`'s pass stored for the first time, to whom `whom` says: the one way new
/// mail is said, by a watch and by a window.
pub(crate) async fn announce_new(
    store: &Store,
    report: &AccountReport,
    notifier: &dyn Notifier,
    whom: Whom,
    at: Timestamp,
) -> Result<(), CoreError> {
    crate::notify::announce(
        store,
        report.account.clone(),
        &report.counts.arrived,
        &report.counts.noted,
        notifier,
        whom,
        at,
    )
    .await
    .map(drop)
}

/// What a watch says of a pass that has ended, and what it announces of it.
///
/// The pass is told first, so a notification never announces mail the caller has not yet heard
/// was fetched. A failure to announce is told and does not stop the watch: mail that cannot be
/// announced is still mail worth fetching. A snooze that has ended and a message that was not
/// sent are said after any pass, however it ended. Only a pass that ran announces mail; the follow-up
/// reminders are swept after it, because what it fetched may be the reply one was waiting for or
/// the Sent copy a composer's reminder was waiting to join, and one may simply have come due.
/// Only a watch that announces sweeps, so that a reminder coming back is said by whoever brings
/// it back: a quiet watch leaves it to the window.
pub async fn told(
    end: &PassEnd,
    announce: Announce<'_>,
    at: Timestamp,
    tell: &(dyn Fn(Watched) + Sync),
) {
    tell(Watched::Pass(end.clone()));
    let Announce::To {
        store,
        notifier,
        whom,
    } = announce
    else {
        return;
    };
    let heard = whom();
    let said = async {
        crate::snooze::announce_back(store, Some(notifier), heard, at).await?;
        crate::not_sent::announce(store, Some(notifier)).await?;
        Ok::<(), CoreError>(())
    };
    if let Err(why) = said.await {
        tell(Watched::RemindersFailed {
            why: why.to_string(),
        });
    }
    let PassEnd::Finished(report) = end else {
        return;
    };
    if let Err(why) = announce_new(store, report, notifier, heard, at).await {
        tell(Watched::AnnounceFailed {
            address: report.address.clone(),
            why: why.to_string(),
        });
    }
    if let Err(why) = crate::follow_up::sweep_and_announce(store, Some(notifier), at).await {
        tell(Watched::RemindersFailed {
            why: why.to_string(),
        });
    }
}

/// What a watch asks again as each pass goes by, so that a setting changed while it runs is
/// followed from the next pass: `whom` is whose new mail it says, asked as each pass ends, and
/// `junk` is how the junk filter behaves, asked as each pass starts. Owned and `Send + Sync`,
/// as the watch's scheduler is.
#[derive(Clone)]
pub struct Live {
    pub whom: Arc<dyn Fn() -> Whom + Send + Sync>,
    pub junk: Arc<dyn Fn() -> Policy + Send + Sync>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Live(..)")
    }
}

impl SyncOps<'_> {
    /// Keep syncing for as long as the caller lets it: `mailo watch`, and the watch mailo.app runs
    /// in its own process while it is open (`mail_app::background`). It returns only for a reason
    /// not to start; an account whose sign-in is refused is left until it is signed in again.
    ///
    /// `notifier` is where what each pass fetches is announced: the desktop's service in the
    /// binary, `None` for a watch that says nothing aloud. Each other thing the watch would say
    /// is handed to `tell` as it happens ([`Watched`]) and the caller words it. `live` is what is
    /// asked again as each pass goes by.
    ///
    /// `accounts` moves when the accounts may have changed: each time, they are read again, so an
    /// account added in a window is fetched on the watch's schedule from then on, and one removed
    /// stops being; one whose pass finished elsewhere since is told it was signed in ([`follow`]).
    /// `wanted` is what a window of this process is about to read and fetching itself
    /// (`crate::client::Client::wanted`): each pass fetches bodies around it. `mailo watch` has
    /// no window and passes the default.
    pub async fn watch(
        &self,
        notifier: Option<Arc<dyn Notifier>>,
        live: Live,
        tell: Arc<dyn Fn(Watched) + Send + Sync>,
        accounts: Accounts,
        wanted: Wanted,
    ) -> Result<(), CoreError> {
        let Live { whom, junk } = live;
        let mail = self.0;
        // Read once up front: an unreadable registry is a reason not to start, where it would
        // otherwise fail every pass.
        mail.clients()?;
        let host = Arc::new(Watching {
            mail: mail.clone(),
            notifier,
            whom,
            junk,
            tell,
            wanted,
        });
        let (tx, mut inbox) = tokio::sync::mpsc::unbounded_channel();
        let scheduler = Scheduler::new(
            host.clone(),
            mail.store().clone(),
            BTreeMap::new(),
            BTreeMap::new(),
            tx.clone(),
        );
        // The accounts are read once, as they always were: one made since is the window's to
        // tell the next watch about.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the send fails only once the scheduler has stopped, and then nobody is left to tell"
        )]
        let _ = tx.send(Note::Accounts(intervals(mail).await));
        tokio::select! {
            () = scheduler.run(&mut inbox) => {}
            () = follow(accounts, mail, tx) => {}
        }
        Ok(())
    }
}

/// Each account with a server and how often it wants a pass, as they are now. Accounts that
/// cannot be read are none, and logged.
async fn intervals(mail: &Mail) -> Vec<(AccountId, std::time::Duration)> {
    let accounts = mail
        .roster()
        .await
        .or_log_default("the accounts could not be read");
    super::due::intervals(&accounts)
}

/// When each account with a server last finished a pass, as the store has it, whichever process
/// ran the pass. Accounts that cannot be read are none, and logged.
pub async fn finished(mail: &Mail) -> BTreeMap<AccountId, Option<Timestamp>> {
    let mut finished = BTreeMap::new();
    for (account, _) in intervals(mail).await {
        let read_back = async {
            let mut read = mail.store().read().await?;
            mail_store::account::passes(&mut read, &account).await
        }
        .await;
        let passes = read_back
            .or_log_default("an account's last pass could not be read")
            // an account with no record has not finished a pass
            .unwrap_or_default();
        finished.insert(account, passes.finished);
    }
    finished
}

/// Tell the scheduler the accounts as they are now each time `accounts` moves. Never returns: the
/// scheduler's end is the watch's.
///
/// An account whose pass finished in another process since the last look (a window that signed
/// it in) is told [`Event::SignedIn`]: a link here that stopped, for want of a sign-in or for
/// good, starts again, and any other link takes no notice.
pub async fn follow(mut accounts: Accounts, mail: &Mail, tx: UnboundedSender<Note>) {
    let mut seen = finished(mail).await;
    while accounts.changed().await.is_ok() {
        // Both are read before either is told, so what is told of one look is of one moment.
        let listed = intervals(mail).await;
        let now = finished(mail).await;
        // The send fails only once the scheduler has stopped, and then nobody is left to tell.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the send fails only once the scheduler has stopped, and then nobody is left to tell"
        )]
        let _ = tx.send(Note::Accounts(listed));
        for (account, at) in &now {
            if at.is_some() && seen.get(account) != Some(at) {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "a scheduler that has stopped has no link left to start"
                )]
                let _ = tx.send(Note::Event(account.clone(), Event::SignedIn));
            }
        }
        seen = now;
    }
    std::future::pending::<()>().await;
}

/// Why a pass did not end in an answer.
#[derive(Debug, thiserror::Error)]
enum Stopped {
    #[error("{0}")]
    Failed(CoreError),
    #[error("the sync pass stopped: {0}")]
    Panicked(String),
}

/// `pass`, with a panic in it turned into a failed pass. The scheduler runs on the watch's own
/// task, so a panic left to unwind would end the watch; a failed pass is one it backs off from
/// and tries again, as the window's does ([`outcome`]).
async fn survive<T>(
    pass: impl std::future::Future<Output = Result<T, CoreError>>,
) -> Result<T, Stopped> {
    use futures_util::FutureExt;
    match std::panic::AssertUnwindSafe(pass).catch_unwind().await {
        Ok(done) => done.map_err(Stopped::Failed),
        Err(panicked) => {
            let what = panicked
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| panicked.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a pass panicked".to_owned());
            log::error!("a sync pass panicked: {what}");
            Err(Stopped::Panicked(what))
        }
    }
}

/// What a watch gives the scheduler to run its passes with. It owns all it uses, so the
/// scheduler can be a task of its own.
struct Watching {
    mail: Mail,
    /// Where what a pass fetched is announced; none for a watch that says nothing aloud.
    notifier: Option<Arc<dyn Notifier>>,
    /// Whose new mail is said, asked as each pass ends.
    whom: Arc<dyn Fn() -> Whom + Send + Sync>,
    /// How the junk filter behaves, asked as each pass starts.
    junk: Arc<dyn Fn() -> Policy + Send + Sync>,
    tell: Arc<dyn Fn(Watched) + Send + Sync>,
    /// What the window of this process is about to read, if there is one.
    wanted: Wanted,
}

impl Watching {
    /// The handle a pass runs over: the watch's, with the junk filter as it is set now.
    fn mail_now(&self) -> Mail {
        self.mail.clone().with_junk((self.junk)())
    }
}

impl Host for Watching {
    fn clock(&self) -> Clock {
        self.mail.clock().clone()
    }

    /// A watch is the one that schedules.
    fn schedule(&self) -> Schedule {
        Schedule::Window
    }

    /// A watch holds the account's connection itself: it is the one that stays open.
    fn daemon(&self) -> Daemon {
        Daemon::Absent
    }

    fn pushers(&self) -> Local<'_, Vec<AccountId>> {
        Box::pin(async move {
            let accounts = self
                .mail
                .roster()
                .await
                .or_log_default("the accounts could not be read");
            live::pushing(self.mail.store(), &accounts).await
        })
    }

    fn folder_in_flight(&self, _: &AccountId) -> bool {
        false
    }

    fn wanted(&self) -> Wanted {
        self.wanted.clone()
    }

    fn contacts(&self, account: AccountId) -> Local<'_, ()> {
        let mail = self.mail_now();
        Box::pin(async move { crate::contacts::sources::refresh_due(&mail, &account).await })
    }

    fn pass(&self, call: PassCall) -> Local<'_, crate::fetch::Event> {
        Box::pin(async move {
            let PassCall {
                account,
                started,
                wanted,
                look,
                cancel,
                progress,
            } = call;
            let say = move |_: AccountId, step: Progress| {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "nobody listening for progress any more is not the pass's concern"
                )]
                let _ = progress.send(step.event());
            };
            let hooks = Hooks {
                progress: Some(Arc::new(say)),
                cancel: BTreeMap::from([(account.clone(), cancel)]),
                wanted,
                now: Some(started),
                look,
            };
            let mail = self.mail_now();
            let done = survive(mail.sync().run_due(std::slice::from_ref(&account), hooks)).await;
            match &done {
                Ok(ends) => {
                    for end in ends {
                        let announce = match &self.notifier {
                            Some(notifier) => Announce::To {
                                store: self.mail.store(),
                                notifier: &**notifier,
                                whom: &*self.whom,
                            },
                            None => Announce::Quietly,
                        };
                        told(end, announce, started, &*self.tell).await;
                    }
                }
                Err(why) => (self.tell)(Watched::RunFailed {
                    why: why.to_string(),
                }),
            }
            outcome(done, account)
        })
    }

    fn listen(&self, call: ListenCall) -> Local<'_, Result<(), Lost>> {
        Box::pin(async move {
            let ListenCall {
                account,
                stop,
                hold,
                heard,
            } = call;
            self.mail
                .sync()
                .listen(account, stop, Some(hold), live::GRACE, &*heard)
                .await
        })
    }

    fn changed(&self, _: Change) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support_tests::{account, caps};
    use mail_store::Store;
    use std::sync::Mutex;

    use mail_domain::*;

    /// A store with one IMAP account, which is what a pass can be asked of.
    async fn store() -> (tempfile::TempDir, Store) {
        let (dir, store) = mail_store::testing::open().await;
        let plan = AccountPlan {
            address: "ada@example.test".to_owned(),
            incoming: Incoming::Imap(Endpoint {
                host: "imap.example.test".to_owned(),
                port: 993,
                tls: Tls::Implicit,
            }),
            outgoing: Outgoing::Nowhere,
            auth: AuthPlan::Password {
                username: Username::SameAsAddress,
                sasl: vec![SaslMech::Plain],
            },
            identities: Vec::new(),
        };
        let caps = AccountCaps {
            watch: WatchMode::Idle,
            ..caps()
        };
        let mut write = store.write().await.unwrap();
        mail_store::account::put(
            &mut write,
            &mail_store::account::NewAccount {
                id: &account(),
                plan: &plan,
                caps: Some(&caps),
                at: caps.observed_at,
            },
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
        (dir, store)
    }

    /// A pass that panics is a failed pass the scheduler backs off from, not the end of the watch.
    #[tokio::test]
    async fn a_pass_that_panics_is_a_failed_pass() {
        let failed = survive::<Vec<PassEnd>>(async { panic!("a bad message") }).await;
        assert!(matches!(&failed, Err(Stopped::Panicked(what)) if what == "a bad message"));
        assert!(matches!(outcome(failed, account()), Event::Failed { .. }));
        // The next one runs as any other.
        assert!(matches!(
            survive(async { Ok::<_, CoreError>(7) }).await,
            Ok(7)
        ));
    }

    /// A watch that runs for days follows the junk filter's setting from its next pass.
    #[tokio::test]
    async fn each_pass_runs_over_the_junk_policy_as_it_is_set_then() {
        use mail_logic::junk::Filtering;
        let (_dir, store) = mail_store::testing::open().await;
        let mail = Mail::new(
            std::sync::Arc::new(store),
            tokio::runtime::Handle::current(),
        );
        let now = Arc::new(Mutex::new(Policy::default()));
        let junk = {
            let now = now.clone();
            move || *now.lock().unwrap()
        };
        let host = Watching {
            mail: mail.clone(),
            notifier: None,
            whom: Arc::new(|| Whom::Everyone),
            junk: Arc::new(junk),
            tell: Arc::new(|_| {}),
            wanted: Wanted::default(),
        };
        assert_eq!(host.mail_now().junk().filtering, Filtering::Off);
        *now.lock().unwrap() = Policy {
            filtering: Filtering::On,
            ..Policy::default()
        };
        assert_eq!(host.mail_now().junk().filtering, Filtering::On);
        assert_eq!(
            mail.junk().filtering,
            Filtering::Off,
            "the handle itself is unchanged"
        );
    }

    /// A watch that idles on an account nobody has signed in hears of it once a window signs it
    /// in: the pass that window finished is in the store, and the watch's link is told so.
    #[tokio::test]
    async fn a_pass_finished_elsewhere_is_a_sign_in_here() {
        let (_dir, store) = store().await;
        let store = std::sync::Arc::new(store);
        let mail = Mail::new(store.clone(), tokio::runtime::Handle::current());
        let (moves, accounts) = tokio::sync::watch::channel(0u64);
        let (tx, mut notes) = tokio::sync::mpsc::unbounded_channel();
        let following = follow(accounts, &mail, tx);
        tokio::pin!(following);
        macro_rules! next {
            () => {
                tokio::select! {
                    () = &mut following => panic!("the follow ended"),
                    note = notes.recv() => note,
                }
            };
        }

        // A look with no pass finished anywhere tells the accounts and nothing else.
        moves.send_modify(|n| *n += 1);
        assert!(matches!(next!(), Some(Note::Accounts(_))));
        assert!(notes.try_recv().is_err(), "a sign-in nobody made");

        let mut write = store.write().await.unwrap();
        mail_store::account::pass_finished(&mut write, &account(), crate::support_tests::now())
            .await
            .unwrap();
        write.commit().await.unwrap();
        moves.send_modify(|n| *n += 1);
        assert!(matches!(next!(), Some(Note::Accounts(_))));
        match next!() {
            Some(Note::Event(signed, Event::SignedIn)) => assert_eq!(signed, account()),
            other => panic!("not a sign-in: {other:?}"),
        }

        // The same pass, looked at again, is not news.
        moves.send_modify(|n| *n += 1);
        assert!(matches!(next!(), Some(Note::Accounts(_))));
        assert!(notes.try_recv().is_err(), "the same pass told twice");
    }

    /// The window's `Wanted` is the watch's: what the window asks first, and claims, is seen by
    /// the passes the watch runs, which a default would not show them.
    #[tokio::test]
    async fn the_watch_hands_its_passes_the_windows_wanted() {
        let (_dir, store) = mail_store::testing::open().await;
        let mail = Mail::new(
            std::sync::Arc::new(store),
            tokio::runtime::Handle::current(),
        );
        let window = Wanted::default();
        let host = Watching {
            mail: mail.clone(),
            notifier: None,
            whom: Arc::new(|| Whom::Everyone),
            junk: Arc::new(Policy::default),
            tell: Arc::new(|_| {}),
            wanted: window.clone(),
        };
        let thread = ThreadId::from_uuid(uuid::Uuid::from_u128(7));
        window.ask_first(&[thread]);
        assert_eq!(Host::wanted(&host).first(), vec![thread]);
    }
}
