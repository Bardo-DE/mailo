//! `mailo watch`: the scheduler the window runs, with its passes announced as they end.
//!
//! The loop is `crate::engine::schedule`'s, so a watch and a window fetch the same way: a link per
//! account, a pass at each account's interval, a connection held to hear the server push where it
//! can, a backoff after a failure, and no pass at all for an account whose credential the server
//! refused. What this adds is what a watch is for. Each pass that ends is handed to the caller
//! ([`Watched`]), what it fetched is announced ([`told`]), and the run ends once every account
//! has stopped for a reason only a person can clear.

use super::report::{Hooks, PassEnd, Progress, Watched, outcome};
use super::{Announce, live};
use crate::engine::schedule::{Change, End, Host, ListenCall, Local, Note, PassCall, Scheduler};
use crate::error::{CoreError, Logged};
use crate::fetch::{Event, Trigger};
use crate::mail::{Clock, Mail, SyncOps};
use crate::runtime::wanted::Wanted;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_logic::junk::Policy;
use mail_logic::notify::{Notifier, Whom};
use mail_logic::schedule::{Daemon, Lost, Schedule};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

/// What a watch's scheduler listens on for a pass someone asked for at the watch's door
/// (`crate::agent::ipc::watching::Watching::asked`): it moves once for each request.
pub type Asked = watch::Receiver<u64>;

/// What a watch says of a pass that has ended, and what it announces of it.
///
/// The pass is told first, so a notification never announces mail the caller has not yet heard
/// was fetched. A failure to announce is told and does not stop the watch: mail that cannot be
/// announced is still mail worth fetching. Only a pass that ran announces; the follow-up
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
    let PassEnd::Finished(report) = end else {
        return;
    };
    let Announce::To {
        store,
        notifier,
        whom,
    } = announce
    else {
        return;
    };
    if let Err(why) = crate::notify::announce(
        store,
        report.account.clone(),
        &report.counts.arrived,
        &report.counts.noted,
        notifier,
        whom(),
        at,
    )
    .await
    {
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
    /// Keep syncing until every account has stopped for a reason worth stopping for.
    ///
    /// IDLE is a connection held open for as long as the server allows, so it needs a process
    /// whose job is to stay open; the window is not that when it is closed, so this is.
    ///
    /// `notifier` is where what each pass fetches is announced: the desktop's
    /// service in the binary, `None` for a watch that says nothing aloud. `whom` is whose new
    /// mail it says, everyone's or the VIPs' alone, asked as each pass ends so that a change of
    /// the setting is followed from the next pass.
    ///
    /// A watch has no end to return a report at, so each thing it would say is handed to `tell`
    /// as it happens ([`Watched`]) and the caller words it. It returns only once every account
    /// has stopped, with how each last ended.
    ///
    /// `junk` is how the junk filter behaves, asked as each pass starts, as `whom` is asked as
    /// each ends: a handle's own setting is the one it was built with, which a watch that runs
    /// for days would keep for as long.
    ///
    /// `asked` is the watch's door (`crate::agent::ipc::watching::Watching::asked`): each time it
    /// moves, every account is asked for a pass now, as the window's Sync asks its own.
    pub async fn watch(
        &self,
        notifier: Option<Arc<dyn Notifier>>,
        live: Live,
        tell: Arc<dyn Fn(Watched) + Send + Sync>,
        asked: Option<Asked>,
    ) -> Result<Vec<PassEnd>, CoreError> {
        self.watch_until(
            notifier,
            live,
            tell,
            asked,
            None,
            End::WhenStuck,
            Wanted::default(),
        )
        .await
    }

    /// [`watch`](Self::watch), for a watch that follows the accounts: `mailo watch`, and the one
    /// mailo.app runs in its own process while it is open (`mail_app::background`).
    ///
    /// `accounts` moves when the accounts may have changed: each time, they are read again, so an
    /// account added in a window of the same process is fetched on the watch's schedule from then
    /// on, and one removed stops being; one whose pass finished elsewhere since is told it was
    /// signed in ([`follow`]). `end` is when the run returns: [`End::WhenStuck`] for a run that
    /// has nothing left to do once every account is refused; [`End::Never`] for a watch that
    /// runs for the session (`mailo watch`, the app's), which a sign-in may bring back to life.
    /// `wanted` is what that window is about to read and fetching itself
    /// (`crate::client::Client::wanted`): each pass fetches bodies around it, as the window's own
    /// passes do. `mailo watch` has no window and passes the default.
    #[expect(
        clippy::too_many_arguments,
        reason = "the notifier, the window's hooks, the end and the wanted fetch are each the caller's own"
    )]
    pub async fn watch_until(
        &self,
        notifier: Option<Arc<dyn Notifier>>,
        live: Live,
        tell: Arc<dyn Fn(Watched) + Send + Sync>,
        asked: Option<Asked>,
        accounts: Option<Asked>,
        end: End,
        wanted: Wanted,
    ) -> Result<Vec<PassEnd>, CoreError> {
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
            ends: Mutex::new(BTreeMap::new()),
        });
        let (tx, inbox) = tokio::sync::mpsc::unbounded_channel();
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
            _ = scheduler.run(inbox, end) => {}
            () = answer(asked, mail, tx.clone()) => {}
            () = follow(accounts, mail, tx) => {}
        }
        let mut ends = std::mem::take(&mut *host.ends());
        // In the order the accounts are configured.
        Ok(mail
            .roster()
            .await?
            .iter()
            .filter_map(|account| ends.remove(&account.id))
            .collect())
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

/// Ask every account for a pass each time `asked` moves, as a person's Sync does: a pass starts
/// at once on a link at rest (a parked IDLE holds a connection of its own and is not in the
/// way), and a link already in a pass is in the middle of what was asked for. Never returns: the
/// scheduler's end is the watch's.
pub async fn answer(asked: Option<Asked>, mail: &Mail, tx: UnboundedSender<Note>) {
    if let Some(mut asked) = asked {
        while asked.changed().await.is_ok() {
            for (account, _) in intervals(mail).await {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the send fails only once the scheduler has stopped, and then nobody is left to ask"
                )]
                let _ = tx.send(Note::Event(account, Event::Start(Trigger::Manual)));
            }
        }
    }
    std::future::pending::<()>().await;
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

/// Tell the scheduler the accounts as they are now each time `accounts` moves. Never returns, as
/// [`answer`] does not.
///
/// An account whose pass finished in another process since the last look (a window that signed
/// it in) is told [`Event::SignedIn`]: a link here that stopped for want of a sign-in starts
/// again, and any other link takes no notice.
pub async fn follow(accounts: Option<Asked>, mail: &Mail, tx: UnboundedSender<Note>) {
    if let Some(mut accounts) = accounts {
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
    /// How each account's latest pass ended.
    ends: Mutex<BTreeMap<AccountId, PassEnd>>,
}

impl Watching {
    /// How each account's latest pass ended. A panic elsewhere while it was held cannot leave
    /// it half-changed, so a poisoned lock is still good.
    fn ends(&self) -> std::sync::MutexGuard<'_, BTreeMap<AccountId, PassEnd>> {
        self.ends.lock().unwrap_or_else(PoisonError::into_inner)
    }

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

    fn pass(&self, call: PassCall) -> Local<'_, crate::fetch::Event> {
        Box::pin(async move {
            let PassCall {
                account,
                started,
                wanted,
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
                        self.ends().insert(end.account(), end.clone());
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
    use tokio_util::sync::CancellationToken;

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
            ends: Mutex::new(BTreeMap::new()),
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

    /// A pass is a future that can be spawned: `Send`, so that a scheduler holding it can be a
    /// task. Never polled; the check is that it compiles.
    #[tokio::test]
    async fn a_pass_can_be_sent_to_another_thread() {
        fn sendable<T: Send>(_: T) {}
        let (_dir, store) = mail_store::testing::open().await;
        let mail = Mail::new(
            std::sync::Arc::new(store),
            tokio::runtime::Handle::current(),
        );
        let ops = mail.sync();
        sendable(ops.run(Hooks::default()));
        let host = Watching {
            mail: mail.clone(),
            notifier: None,
            whom: Arc::new(|| Whom::Everyone),
            junk: Arc::new(Policy::default),
            tell: Arc::new(|_| {}),
            wanted: Wanted::default(),
            ends: Mutex::new(BTreeMap::new()),
        };
        let (progress, _said) = tokio::sync::mpsc::unbounded_channel();
        sendable(host.pass(PassCall {
            account: account(),
            started: crate::support_tests::now(),
            wanted: Wanted::default(),
            cancel: CancellationToken::new(),
            progress,
        }));
    }

    /// A Sync asked for at the watch's door was refused, so a window that left fetching to the
    /// watch had a Sync that did nothing. Now each ask is a manual pass of every account, on
    /// the watch's own scheduler.
    #[tokio::test]
    async fn an_ask_at_the_door_starts_a_pass_of_every_account() {
        let (_dir, store) = store().await;
        let mail = Mail::new(
            std::sync::Arc::new(store),
            tokio::runtime::Handle::current(),
        );
        let (asks, asked) = tokio::sync::watch::channel(0u64);
        let (tx, mut notes) = tokio::sync::mpsc::unbounded_channel();
        let answering = answer(Some(asked), &mail, tx);
        tokio::pin!(answering);

        // Nothing is started before anyone asks.
        tokio::select! {
            biased;
            () = &mut answering => panic!("the answer ended"),
            () = tokio::task::yield_now() => {}
        }
        assert!(notes.try_recv().is_err(), "a pass nobody asked for");

        asks.send_modify(|n| *n += 1);
        let note = tokio::select! {
            () = &mut answering => panic!("the answer ended"),
            note = notes.recv() => note,
        };
        match note {
            Some(Note::Event(started, Event::Start(Trigger::Manual))) => {
                assert_eq!(started, account());
            }
            other => panic!("not a manual pass: {other:?}"),
        }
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
        let following = follow(Some(accounts), &mail, tx);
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
            ends: Mutex::new(BTreeMap::new()),
        };
        let thread = ThreadId::from_uuid(uuid::Uuid::from_u128(7));
        window.ask_first(&[thread]);
        assert_eq!(Host::wanted(&host).first(), vec![thread]);
    }
}
