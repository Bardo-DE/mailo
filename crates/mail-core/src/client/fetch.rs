//! Fetching mail: every account's [`Link`], and the one scheduler that moves them.
//!
//! The scheduler is `crate::schedule`, the loop `mailo watch` runs too. The client runs it
//! once, however many callers ask ([`crate::client::Client::fetch`]): as a task on the client's
//! runtime, so it outlives whoever started it.
//!
//! What reaches a server is lent by the caller as [`Seams`]: the pass, the push, the folder
//! fetch, and who else schedules. The program lends the servers; a test lends its own.
//!
//! Where every account stands is one value, [`Fetched`], told to whoever follows it
//! ([`crate::client::Client::fetched`]). What it means to a person is the caller's.
//!
//! A send leaves with a pass, and a polled account's next pass may be minutes away: so when a
//! send queued for later (or held for Undo) comes due, its account is asked for a pass then
//! ([`outbox`]).

use crate::client::handle::{Shared, survive};
use crate::fetch::{FolderEffect, FolderEvent};
use crate::mail::Clock;
use crate::schedule::{
    self, Change, Heard, Hold, Host, ListenCall, Local, Note, PassCall, Scheduler,
};
use crate::sync::report::{Hooks, PassEnd, Progress, outcome};
use futures_util::future::BoxFuture;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{MailboxRef, Retry};
use mail_logic::accounts::Accounts;
pub use mail_logic::fetch::{Event, FolderFetch, Link, Trigger};
use mail_logic::remedy::Offer;
use mail_logic::schedule::{Daemon, Lost, Schedule, Timing};
use mail_store::Store;
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

/// Run one account's pass: the signature of `crate::SyncOps::run_due`. The future is run as a
/// task of the client's runtime.
pub type Pass = Arc<
    dyn Fn(
            Arc<Store>,
            Timestamp,
            AccountId,
            Hooks,
        ) -> BoxFuture<'static, Result<Vec<PassEnd>, String>>
        + Send
        + Sync,
>;

/// Hold one connection of a watch: the signature of `crate::SyncOps::listen`. The future is run
/// as a task of the client's runtime.
pub type Listen = Arc<
    dyn Fn(
            Arc<Store>,
            AccountId,
            CancellationToken,
            Hold,
            Arc<dyn Fn(Heard) + Send + Sync>,
        ) -> BoxFuture<'static, Result<(), Lost>>
        + Send
        + Sync,
>;

/// Which accounts the server can push to: the signature of `crate::sync::live::pushing`.
pub type Pushers =
    Arc<dyn for<'a> Fn(&'a Store, &'a Accounts) -> Local<'a, Vec<AccountId>> + Send + Sync>;

/// The accounts whose server pushes, as the store keeps them: what a program's [`Seams`] say.
pub fn pushers() -> Pushers {
    fn pushing<'a>(store: &'a Store, accounts: &'a Accounts) -> Local<'a, Vec<AccountId>> {
        Box::pin(crate::sync::live::pushing(store, accounts))
    }
    Arc::new(pushing)
}

/// Fetch one folder now: the signature of `crate::SyncOps::folder_now`.
pub type FetchFolder = Arc<
    dyn Fn(Arc<Store>, AccountId, String, Timestamp) -> BoxFuture<'static, Result<PassEnd, String>>
        + Send
        + Sync,
>;

/// Whether the notices speak, and whose new mail they say: the settings as they stand, handed to a
/// pass that runs in a task of the client's, which cannot read what the caller's settings are.
#[derive(Debug, Clone, Copy)]
pub struct Speaking {
    pub on: bool,
    pub whom: mail_logic::notify::Whom,
}

impl Default for Speaking {
    /// Notices on, for everyone's mail, as the setting's default is.
    fn default() -> Self {
        Speaking {
            on: true,
            whom: mail_logic::notify::Whom::Everyone,
        }
    }
}

/// Where what a pass stored is announced, and the settings that say whether it is.
#[derive(Clone)]
pub struct Announce {
    pub notifier: Arc<dyn mail_logic::notify::Notifier>,
    pub speaking: Arc<std::sync::Mutex<Speaking>>,
}

impl std::fmt::Debug for Announce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Announce(..)")
    }
}

/// Say what each finished pass in `ends` stored, as `mailo watch` does. A message is an arrival
/// only on the pass that first stores it, so a watch and a window running side by side seldom both announce one.
async fn announce(store: &Store, ends: &[PassEnd], on: &Announce, at: Timestamp) {
    let speaks = *on
        .speaking
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !speaks.on {
        return;
    }
    for end in ends {
        let PassEnd::Finished(report) = end else {
            continue;
        };
        if let Err(why) =
            crate::sync::watcher::announce_new(store, report, on.notifier.as_ref(), speaks.whom, at)
                .await
        {
            log::warn!(
                "new mail for {} could not be announced: {why}",
                report.address
            );
        }
    }
}

/// What fetching reaches outside the client.
///
/// The client keeps these for as long as it lives, so none may own a [`Client`](crate::client::Client):
/// that is an `Arc` cycle, and the client's tasks are never stopped. A seam that needs the
/// client holds a [`WeakClient`](crate::client::WeakClient).
#[derive(Clone)]
pub struct Seams {
    pub pass: Pass,
    pub listen: Listen,
    pub pushers: Pushers,
    /// Where a pass that stored mail says so.
    pub announce: Option<Announce>,
    /// Whether the background daemon holds the one connection per account.
    pub daemon: Arc<dyn Fn() -> Daemon + Send + Sync>,
    /// Who schedules: this process, or a `mailo watch` beside it. Asked every time.
    pub schedule: Arc<dyn Fn() -> Schedule + Send + Sync>,
    pub folder: FetchFolder,
    pub timing: Timing,
}

impl std::fmt::Debug for Seams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Seams")
            .field("timing", &self.timing)
            .finish_non_exhaustive()
    }
}

/// Where every account's fetching stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fetched {
    /// Whether the accounts have been found yet: false from the ask to fetch until the fetching
    /// task has read them, so a front end does not take the empty `links` for accounts none.
    pub began: bool,
    /// Each account that has a server, and its link.
    pub links: BTreeMap<AccountId, Link>,
    /// What each account's last pass offered beside its failure ([`offer_of`]).
    pub offers: BTreeMap<AccountId, Offer>,
    /// Each folder fetched because it was opened, and where that stands.
    pub folders: BTreeMap<(AccountId, String), FolderFetch>,
}

impl Fetched {
    /// Where a folder's fetch on opening stands. A folder never opened is `Unfetched`.
    pub fn folder(&self, account: &AccountId, path: &str) -> FolderFetch {
        self.folders
            .get(&(account.clone(), path.to_owned()))
            .cloned()
            // a folder never fetched has no state yet
            .unwrap_or_default()
    }
}

/// The longest the outbox is left unread while nothing in it is due: what a send queued by
/// another process waits at most.
const OUTBOX_AT_MOST: Duration = Duration::from_secs(60);

/// How soon a send that came due while its account was fetching is asked for again: that pass
/// began before it was due, so it may have gone by the outbox already.
const OUTBOX_AGAIN: Duration = Duration::from_secs(1);

/// A folder to fetch, and when it was asked for.
type FolderAsk = (AccountId, String, Timestamp);

/// Fetching, as the client holds it once it was asked to fetch.
pub(crate) struct Fetcher {
    seams: Seams,
    tx: UnboundedSender<Note>,
    folders_tx: UnboundedSender<FolderAsk>,
    /// What the scheduler and the folder fetches receive, until they are started.
    inboxes: Mutex<Option<(UnboundedReceiver<Note>, UnboundedReceiver<FolderAsk>)>>,
    state: tokio::sync::watch::Sender<Arc<Fetched>>,
    /// What the scheduler was last told of the accounts. Held while they are read, so a reading
    /// begun earlier cannot be told after a later one.
    told: tokio::sync::Mutex<Told>,
    /// Woken when the outbox changed.
    outbox: tokio::sync::Notify,
}

/// The accounts as the store and the person's settings have them now.
async fn read_accounts(config: Option<&std::path::Path>, store: &Store) -> Option<Accounts> {
    let settings = crate::gather::settings(config, Default::default());
    crate::gather::accounts(store, &settings)
        .await
        .inspect_err(|why| log::warn!("the accounts could not be read: {why}"))
        // Said above.
        .ok()
}

/// The accounts as the scheduler knows them.
#[derive(Debug, Default, PartialEq)]
struct Told {
    /// How often each account wants a pass.
    every: Vec<(AccountId, Duration)>,
    /// The accounts found pushed to: a relay set on an account's page changes this without
    /// changing any interval, and the scheduler reads the accounts again when told.
    pushed: Vec<AccountId>,
}

impl Fetcher {
    /// Fetching asked for, nothing read yet: the accounts are found by [`Self::begin`], on the
    /// task that fetches, so asking from the window's thread reads no store.
    pub(crate) fn new(seams: Seams) -> Fetcher {
        let (tx, inbox) = unbounded_channel();
        let (folders_tx, folders) = unbounded_channel();
        Fetcher {
            seams,
            tx,
            folders_tx,
            inboxes: Mutex::new(Some((inbox, folders))),
            state: tokio::sync::watch::Sender::new(Arc::new(Fetched::default())),
            told: tokio::sync::Mutex::default(),
            outbox: tokio::sync::Notify::new(),
        }
    }

    /// Find the accounts to fetch and where each one's link stands, and tell the scheduler. Reads
    /// the store, so it is called from the fetching task and never from the caller.
    async fn begin(&self, config: Option<&std::path::Path>, store: &Store, now: Timestamp) {
        let mut told = self.told.lock().await;
        // Those it knew before when they cannot be read just now, which at the start are none.
        if let Some(accounts) = read_accounts(config, store).await {
            *told = Told {
                every: crate::sync::due::intervals(&accounts),
                pushed: (self.seams.pushers)(store, &accounts).await,
            };
        }
        let every = told.every.clone();
        let links = schedule::initial(store, &every, now).await;
        self.change(|fetched| {
            fetched.links = links;
            fetched.began = true;
        });
        // What the scheduler hears first: the accounts are known, and which to watch follows.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the receiver is held in `inboxes`, so the send is not refused"
        )]
        let _ = self.tx.send(Note::Accounts(every));
    }

    /// The outbox changed: a send may have been queued, or have left.
    pub(crate) fn outbox_moved(&self) {
        self.outbox.notify_one();
    }

    pub(crate) fn fetched(&self) -> tokio::sync::watch::Receiver<Arc<Fetched>> {
        self.state.subscribe()
    }

    pub(crate) fn tell(&self, account: AccountId, event: Event) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "fails only once the scheduler has stopped, and then nobody is left to tell"
        )]
        let _ = self.tx.send(Note::Event(account, event));
    }

    fn change(&self, edit: impl FnOnce(&mut Fetched)) {
        self.state
            .send_modify(|fetched| edit(Arc::make_mut(fetched)));
    }

    /// The accounts may have changed: tell the scheduler when they have.
    pub(crate) async fn accounts(&self, config: Option<&std::path::Path>, store: &Store) {
        let mut told = self.told.lock().await;
        // Fetching goes on for the accounts it knows when they cannot be read just now.
        let Some(accounts) = read_accounts(config, store).await else {
            return;
        };
        let now = Told {
            every: crate::sync::due::intervals(&accounts),
            pushed: (self.seams.pushers)(store, &accounts).await,
        };
        if *told != now {
            let every = now.every.clone();
            *told = now;
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the send fails only once the scheduler has stopped, and then nobody is left to tell"
            )]
            let _ = self.tx.send(Note::Accounts(every));
        }
    }

    /// A folder's place was chosen: fetch it, unless that was done a moment ago or a pass is
    /// running on its account, which writes the same rows.
    pub(crate) fn open_folder(&self, mailbox: MailboxRef, now: Timestamp) {
        let MailboxRef { account, path } = mailbox;
        let before = self.state.borrow().clone();
        if before.links.get(&account).is_none_or(Link::is_busy) {
            return;
        }
        let (next, effect) = before.folder(&account, &path).step(FolderEvent::Open, now);
        self.change(|fetched| {
            fetched
                .folders
                .insert((account.clone(), path.clone()), next);
        });
        if effect == Some(FolderEffect::Fetch) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the send fails only once the scheduler has stopped, and then nobody is left to tell"
            )]
            let _ = self.folders_tx.send((account, path, now));
        }
    }

    /// Every folder fetched on opening is fetched again the next time it is opened.
    pub(crate) fn forget_folders(&self, now: Timestamp) {
        self.change(|fetched| {
            for folder in fetched.folders.values_mut() {
                *folder = folder.step(FolderEvent::Forget, now).0;
            }
        });
    }
}

/// What a finished fetch on opening says to its folder. A refused sign-in, or a fetch that never
/// ran, is a refusal in the server's words; a fetch that ran is done, whatever else went wrong,
/// since a folder partly up to date is still one to read. One cancelled is refused with nothing
/// said, so the next opening fetches it.
pub fn ended(done: Result<PassEnd, String>) -> FolderEvent {
    match done {
        Err(why) => FolderEvent::Refused(why),
        Ok(PassEnd::Failed { error, .. }) => FolderEvent::Refused(error.to_string()),
        Ok(PassEnd::Cancelled { .. }) => FolderEvent::Refused(String::new()),
        Ok(end @ PassEnd::Finished(_)) => match end.event() {
            Event::Failed {
                retry: Retry::NeedsReauth,
                why,
                ..
            } => FolderEvent::Refused(why),
            _ => FolderEvent::Done,
        },
    }
}

/// What a run offered `account`: the [`Offer`] its pass failed with, if it failed with one.
///
/// Kept beside the link rather than in it, because the link is the scheduler's and an offer
/// says nothing about when to try again. Every pass's end replaces it.
pub fn offer_of(done: &Result<Vec<PassEnd>, String>, account: &AccountId) -> Option<Offer> {
    // a pass that failed offers nothing
    done.as_ref().ok()?.iter().find_map(|end| match end {
        PassEnd::Failed {
            account: failed,
            offer,
            ..
        } if failed == account => *offer,
        _ => None,
    })
}

/// The client, as the scheduler's host.
struct ClientHost {
    shared: Arc<Shared>,
}

impl ClientHost {
    fn fetcher(&self) -> &Fetcher {
        self.shared
            .fetcher()
            .expect("the scheduler runs only once fetching was asked for")
    }
}

impl Host for ClientHost {
    fn clock(&self) -> Clock {
        self.shared.clock()
    }

    fn schedule(&self) -> Schedule {
        (self.fetcher().seams.schedule)()
    }

    fn daemon(&self) -> Daemon {
        (self.fetcher().seams.daemon)()
    }

    fn pushers(&self) -> Local<'_, Vec<AccountId>> {
        Box::pin(async move { self.fetcher().told.lock().await.pushed.clone() })
    }

    fn folder_in_flight(&self, account: &AccountId) -> bool {
        self.fetcher()
            .state
            .borrow()
            .folders
            .iter()
            .any(|((one, _), fetch)| one == account && *fetch == FolderFetch::Fetching)
    }

    fn timing(&self) -> Timing {
        self.fetcher().seams.timing
    }

    fn wanted(&self) -> crate::wanted::Wanted {
        self.shared.wanted.clone()
    }

    fn contacts(&self, account: AccountId) -> Local<'_, ()> {
        let mail = self.shared.mail();
        let stop = self.shared.stop.clone();
        Box::pin(async move {
            // A task of its own, as a pass is: a panic ends it alone, and a stop ends it.
            let done = self
                .shared
                .tracker
                .spawn_on(
                    async move {
                        tokio::select! {
                            () = stop.cancelled() => {}
                            () = crate::contacts::sources::refresh_due(&mail, &account) => {}
                        }
                    },
                    &self.shared.runtime,
                )
                .await;
            if let Err(why) = done {
                log::error!("syncing contacts stopped: {why}");
            }
        })
    }

    fn pass(&self, call: PassCall) -> Local<'_, Event> {
        let store = self.shared.store_arc();
        let pass = self.fetcher().seams.pass.clone();
        let announcing = self.fetcher().seams.announce.clone();
        Box::pin(async move {
            let PassCall {
                account,
                started,
                wanted,
                look,
                cancel,
                progress,
            } = call;
            let this_account = account.clone();
            let said = move |_: AccountId, step: Progress| {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the scheduler stops listening only once it is gone"
                )]
                let _ = progress.send(step.event());
            };
            let hooks = Hooks {
                progress: Some(Arc::new(said)),
                cancel: BTreeMap::from([(this_account.clone(), cancel)]),
                wanted,
                now: Some(started),
                look,
            };
            // A task of its own, so that a pass that panics ends alone, and a stop waits for it.
            let done = self
                .shared
                .tracker
                .spawn_on(
                    async move { pass(store, started, this_account, hooks).await },
                    &self.shared.runtime,
                )
                .await
                .unwrap_or_else(|e| Err(format!("the sync pass stopped: {e}")));
            if let (Some(on), Ok(ends)) = (&announcing, &done) {
                announce(&self.shared.store_arc(), ends, on, started).await;
            }
            let offer = offer_of(&done, &account);
            if self.fetcher().state.borrow().offers.get(&account) != offer.as_ref() {
                self.fetcher().change(|fetched| match offer {
                    Some(offer) => {
                        fetched.offers.insert(account.clone(), offer);
                    }
                    None => {
                        fetched.offers.remove(&account);
                    }
                });
            }
            // What the pass stored reaches the client as the store's own commits.
            outcome(done, account)
        })
    }

    fn listen(&self, call: ListenCall) -> Local<'_, Result<(), Lost>> {
        let store = self.shared.store_arc();
        let listen = self.fetcher().seams.listen.clone();
        Box::pin(async move {
            let ListenCall {
                account,
                stop,
                hold,
                heard,
            } = call;
            // A task of its own, as a pass has.
            self.shared
                .tracker
                .spawn_on(
                    async move { listen(store, account, stop, hold, heard).await },
                    &self.shared.runtime,
                )
                .await
                .unwrap_or_else(|e| {
                    Err(Lost {
                        retry: Retry::Fatal,
                        why: format!("the watch stopped: {e}"),
                    })
                })
        })
    }

    fn changed(&self, change: Change) {
        match change {
            Change::Link(account, link) => self.fetcher().change(|fetched| {
                fetched.links.insert(account, link);
            }),
            Change::Gone(account) => self.fetcher().change(|fetched| {
                fetched.links.remove(&account);
                fetched.offers.remove(&account);
                fetched.folders.retain(|(one, _), _| *one != account);
            }),
        }
    }
}

/// Fetching for `shared`, run until it is dropped: the scheduler, and the folders fetched on
/// opening. Ends at once when it has been started already.
pub(crate) async fn run(shared: Arc<Shared>) {
    let Some(fetcher) = shared.fetcher() else {
        return;
    };
    let Some((inbox, asked)) = fetcher.inboxes.lock().take() else {
        return;
    };
    tokio::join!(
        folders(shared.clone(), asked),
        outbox(shared.clone()),
        passes(shared.clone(), inbox)
    );
}

/// The scheduler, begun again from the accounts as they are whenever it panics: what it was doing
/// ends with it, and mail goes on being fetched.
async fn passes(shared: Arc<Shared>, mut inbox: UnboundedReceiver<Note>) {
    let Some(fetcher) = shared.fetcher() else {
        return;
    };
    let host = Arc::new(ClientHost {
        shared: shared.clone(),
    });
    loop {
        let scheduling = async {
            fetcher
                .begin(shared.config_dir().as_deref(), shared.store(), shared.now())
                .await;
            let links = fetcher.state.borrow().links.clone();
            let every = fetcher.told.lock().await.every.iter().cloned().collect();
            let tx = fetcher.tx.clone();
            Scheduler::new(host.clone(), shared.store_arc(), links, every, tx)
                .run(&mut inbox)
                .await
        };
        if survive("fetching mail", scheduling).await.is_some() {
            return;
        }
        shared.clock().sleep(fetcher.seams.timing.retry).await;
    }
}

/// Fetch each folder asked for, each in a task of its own, and say how it went. The fetches are
/// tasks of this one: ending it ends them.
async fn folders(shared: Arc<Shared>, mut asked: UnboundedReceiver<FolderAsk>) {
    let mut running = tokio::task::JoinSet::new();
    loop {
        let (account, path, now) = tokio::select! {
            Some(ask) = asked.recv() => ask,
            // A fetch that ended; only the asks ending ends this.
            Some(_) = running.join_next(), if !running.is_empty() => continue,
            else => return,
        };
        let shared = shared.clone();
        running.spawn(async move {
            let Some(fetcher) = shared.fetcher() else {
                return;
            };
            let (fetch, store) = (fetcher.seams.folder.clone(), shared.store_arc());
            let (one, at) = (account.clone(), path.clone());
            let done = shared
                .tracker
                .spawn_on(
                    async move { fetch(store, one, at, now).await },
                    &shared.runtime,
                )
                .await
                .unwrap_or_else(|e| Err(format!("fetching stopped: {e}")));
            let (event, at) = (ended(done), shared.now());
            fetcher.change(|fetched| {
                let folder = fetched.folders.entry((account, path)).or_default();
                *folder = folder.step(event, at).0;
            });
        });
    }
}

/// When the next send of `account` never yet tried is due after `after`.
async fn next_due(
    store: &Store,
    account: &AccountId,
    after: Timestamp,
) -> Result<Option<Timestamp>, mail_store::StoreError> {
    let mut read = store.read().await?;
    mail_store::outbox::next_fresh(&mut read, account, after).await
}

/// Ask each account for a pass when a send in its outbox comes due: one queued for later, or
/// held for Undo. Sends already due when fetching began go with the first pass.
async fn outbox(shared: Arc<Shared>) {
    let Some(fetcher) = shared.fetcher() else {
        return;
    };
    let began = shared.now();
    while survive("looking for sends due", due_sends(&shared, fetcher, began))
        .await
        .is_none()
    {
        shared.clock().sleep(fetcher.seams.timing.retry).await;
    }
}

/// [`outbox`], for the sends that come due after `began`.
async fn due_sends(shared: &Shared, fetcher: &Fetcher, began: Timestamp) {
    // Per account, the moment up to which its sends have been asked for.
    let mut asked: BTreeMap<AccountId, Timestamp> = BTreeMap::new();
    loop {
        let now = shared.now();
        let accounts: Vec<AccountId> = fetcher
            .told
            .lock()
            .await
            .every
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        // The moment to look again, kept as a moment rather than a span: the reads below take
        // time, and a span measured from before them would wake late by as much.
        let mut wake = now + OUTBOX_AT_MOST;
        for account in accounts {
            let after = *asked.entry(account.clone()).or_insert(began);
            // An outbox that cannot be read now is said, and read again on the next look.
            let due = match next_due(shared.store(), &account, after).await {
                Ok(Some(due)) => due,
                Ok(None) => continue,
                Err(why) => {
                    log::warn!("a send's time could not be read: {why}");
                    continue;
                }
            };
            if due > now {
                wake = wake.min(due);
                continue;
            }
            let busy = fetcher
                .state
                .borrow()
                .links
                .get(&account)
                .is_none_or(Link::is_busy);
            if busy {
                wake = wake.min(now + OUTBOX_AGAIN);
            } else {
                fetcher.tell(account.clone(), Event::Start(Trigger::Due));
                asked.insert(account, due);
                wake = now;
            }
        }
        // A moment already passed is no wait; the span is positive otherwise.
        let wait = Duration::try_from(wake.duration_since(shared.now())).unwrap_or_default();
        let clock = shared.clock();
        tokio::select! {
            () = clock.sleep(wait) => {}
            () = fetcher.outbox.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests;

// The words of `mail-core`'s fetch a caller reads: what a pass did, and what a fetch is doing.
pub use mail_logic::fetch::{
    Body, BodyEffect, BodyEvent, Count, Download, DownloadEffect, DownloadEvent, First, Live,
    Pause, RETRY_NOW, Step, Trouble,
};
