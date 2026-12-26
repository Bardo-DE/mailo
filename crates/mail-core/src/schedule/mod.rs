//! The one scheduler of mail fetching: every account's [`Link`], and the loop that moves them.
//!
//! The window and `mailo watch` fetch mail the same way, so they share this. Everything that
//! happens to an account arrives as a [`Note`]: a person's press, a pass's progress and end, a
//! timer's tick, the server's push. Each is given to [`fetch::step`], the next link is reported
//! to the [`Host`] as a [`Change`], and the effects the step asked for are run: a pass, a cancel,
//! a timer. The link is the state and this is the only thing that moves it, so there is no second
//! place where "is it syncing" is decided.
//!
//! What this crate does not know it is lent by the [`Host`]: how a pass is run (and how it is
//! told in words, which is the front end's), how a connection is held to hear the server push,
//! and what to do with a change. The scheduler spawns nothing: it polls what it started on the
//! task that runs [`Scheduler::run`]. That task may be a spawned one, because everything the
//! scheduler holds is owned and `Send`: the host is an `Arc<dyn Host>` (`Send + Sync`, so it
//! may hold only what threads can share: an `Arc`, a `Mutex`, a channel, a callback that is
//! `Send + Sync`), and each future a host hands back is `Send`.
//!
//! A send leaves with a pass, and an account's next pass may be long away: so when something in its
//! outbox comes due, its account is asked for a pass then ([`outbox`]).
//!
//! Beside this, a push is a long-lived watch per account the server can push to ([`live`]); the
//! background daemon and a `mailo watch` are kept from running two ([`Daemon`], [`Schedule`]).

mod delegate;
mod live;
mod outbox;
mod start;
mod tasks;

pub use delegate::{Verdict, verdict};
pub use live::{
    Action, Dirty, Heard, Hold, ListenCall, Push, Reconnect, decide, event_for, reconnect,
};
use mail_logic::schedule::{Daemon, Lost, Schedule, Timing};
pub use start::{Changes, initial, last_synced, link_for, probe, reconcile};
pub use tasks::Local;

use crate::runtime::fetch::{self, Effect, Event, Link, Live, Trigger};
use crate::runtime::pass::Look;
use crate::runtime::wanted::Wanted;
use jiff::{SignedDuration, Timestamp};
use live::{Keeping, Lives, keep};
use mail_domain::AccountId;
use mail_net::time::Clock;
use mail_store::Store;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tasks::{Generations, Task, Tasks};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_util::sync::{CancellationToken, DropGuard};

/// Tell the scheduler `note`. Ignoring a failure is right: the send fails only once the
/// scheduler has stopped, and then there is nobody left to tell.
fn tell(tx: &UnboundedSender<Note>, note: Note) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the send fails only once the scheduler has stopped, and then there is nobody left to tell"
    )]
    let _ = tx.send(note);
}

/// The interval an account is polled at when nothing says otherwise.
const FALLBACK: Duration = Duration::from_secs(300);

/// The interval of an account checked only when a person asks: no timer reaches it, and the
/// scheduler starts no timed pass at it, not even the first one a window or a watch makes of
/// every account. A person's Sync, a folder opened and a pass already asked for still run.
pub const MANUALLY: Duration = Duration::MAX;

/// A timer is set for a little after the time it is for, so that it never wakes a link a
/// moment before the link would agree it is due.
const SLACK: Duration = Duration::from_millis(250);

/// The longest a single timer sleeps. A wake that is further off than this is asked for again.
const FAR: Duration = Duration::from_secs(24 * 3600);

/// How often a pass waiting on a folder fetch looks again.
const POLITE: Duration = Duration::from_millis(200);

/// What reaches the scheduler.
#[derive(Debug)]
pub enum Note {
    /// Something happened to an account's link.
    Event(AccountId, Event),
    /// The accounts that have a server, with how often each wants a pass, are these now.
    Accounts(Vec<(AccountId, Duration)>),
    /// Something in the outbox may have come due: see [`outbox`].
    Outbox,
}

/// What the scheduler reports to its host, in the order it happens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// An account's link is this now.
    Link(AccountId, Link),
    /// The account is gone, with its link and anything running for it.
    Gone(AccountId),
}

/// What the host is asked to run a pass with.
#[derive(Debug)]
pub struct PassCall {
    pub account: AccountId,
    /// When the pass was started: the pass's own now.
    pub started: Timestamp,
    /// What the host's window is about to read and fetching itself ([`Host::wanted`]).
    pub wanted: Wanted,
    pub look: Look,
    /// Ends the pass when cancelled.
    pub cancel: CancellationToken,
    /// Where the pass says where it has got to. Dropped by the host when it has said everything.
    pub progress: UnboundedSender<Event>,
}

/// What the scheduler is lent: the ways to fetch, to listen, and to say what changed.
pub trait Host: Send + Sync {
    /// What time it is and how a wait is timed. A window follows its own clock so a test can
    /// move it.
    fn clock(&self) -> Clock;

    /// Who schedules now: this process, or a `mailo watch` beside it. Asked every time.
    fn schedule(&self) -> Schedule;

    /// Whether the background daemon holds the lock that makes it the one account watcher.
    fn daemon(&self) -> Daemon;

    /// Every account that can be pushed to, as the store describes them now.
    fn pushers(&self) -> Local<'_, Vec<AccountId>>;

    /// Whether a folder of `account` is being fetched on demand, which a pass waits out because
    /// the two write the same rows.
    fn folder_in_flight(&self, account: &AccountId) -> bool;

    fn timing(&self) -> Timing {
        Timing::default()
    }

    /// What this host's window is about to read and fetching itself, which each pass it runs
    /// fetches bodies around. Nothing, for a host with no window: a `mailo watch` cannot know
    /// what a window is looking at, and fetches in the ordinary order.
    fn wanted(&self) -> Wanted {
        Wanted::default()
    }

    /// Run one pass over `call.account`, saying where it is on `call.progress`.
    fn pass(&self, call: PassCall) -> Local<'_, Event>;

    /// Hold one connection to `call.account` and say what it hears on `call.heard`, until
    /// `call.stop` or the connection is lost.
    fn listen(&self, call: ListenCall) -> Local<'_, Result<(), Lost>>;

    /// Sync whatever contacts are due now that a pass of `account` has ended
    /// ([`crate::contacts::sources`]). Nothing, for a host that keeps no address book.
    fn contacts(&self, _account: AccountId) -> Local<'_, ()> {
        Box::pin(std::future::ready(()))
    }

    /// A change to report.
    fn changed(&self, change: Change);
}

/// What the scheduler keeps for each pass, wait and live watch it has started.
///
/// Dropped with the scheduler: dropping a watch stops it, and dropping `stop_all` cancels every
/// pass's token, each a child of `root`.
struct Held {
    root: CancellationToken,
    _stop_all: DropGuard,
    cancels: BTreeMap<AccountId, CancellationToken>,
    passes: Generations,
    wakes: Generations,
    lives: Lives,
    /// The accounts whose contacts are being synced after a pass of theirs.
    contacts: Arc<Mutex<BTreeSet<AccountId>>>,
}

/// The effect runner: the one loop that moves every account's [`Link`].
pub struct Scheduler {
    host: Arc<dyn Host>,
    store: Arc<Store>,
    links: BTreeMap<AccountId, Link>,
    every: BTreeMap<AccountId, Duration>,
    tx: UnboundedSender<Note>,
    held: Held,
    outbox: outbox::Outbox,
    fresh: Vec<Task>,
}

/// The accounts in `running`: a set of ids, whole after any panic elsewhere.
fn lock(running: &Mutex<BTreeSet<AccountId>>) -> MutexGuard<'_, BTreeSet<AccountId>> {
    running.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long to sleep for a wake at `at`, from `now`.
pub fn delay(at: Timestamp, now: Timestamp) -> Duration {
    Duration::try_from(at.duration_since(now).max(SignedDuration::ZERO))
        .unwrap_or(FAR)
        .min(FAR)
        + SLACK
}

impl std::fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scheduler")
            .field("links", &self.links)
            .finish_non_exhaustive()
    }
}

impl Scheduler {
    /// A scheduler over `links`, which are the accounts it already knows (see [`initial`]) with
    /// how often each wants a pass in `every`. `tx` is the sending end of the channel `run`
    /// will receive from, which the scheduler's own timers and watches send to as well.
    pub fn new(
        host: Arc<dyn Host>,
        store: Arc<Store>,
        links: BTreeMap<AccountId, Link>,
        every: BTreeMap<AccountId, Duration>,
        tx: UnboundedSender<Note>,
    ) -> Self {
        let root = CancellationToken::new();
        let now = host.clock().now();
        Scheduler {
            host,
            store,
            links,
            every,
            tx,
            held: Held {
                _stop_all: root.clone().drop_guard(),
                root,
                cancels: BTreeMap::new(),
                passes: Generations::default(),
                wakes: Generations::default(),
                lives: Lives::default(),
                contacts: Arc::default(),
            },
            outbox: outbox::Outbox::new(now),
            fresh: Vec::new(),
        }
    }

    /// Serve `inbox` until it closes or the owner drops this. The first fetch of every account
    /// already known waits one beat. An account stopped for a reason only a person can clear is
    /// left alone, and the run goes on: it may be signed in again.
    pub async fn run(mut self, inbox: &mut UnboundedReceiver<Note>) {
        let known: Vec<AccountId> = self.links.keys().cloned().collect();
        if !known.is_empty() {
            let (tx, beat) = (self.tx.clone(), self.host.timing().beat);
            let clock = self.host.clock();
            self.fresh.push(Box::pin(async move {
                clock.sleep(beat).await;
                for account in known {
                    tell(&tx, Note::Event(account, Event::Start(Trigger::Poll)));
                }
            }));
        }
        self.fresh.push(Box::pin(outbox::knock(
            self.host.clock(),
            self.store.subscribe(),
            self.outbox.next(),
            self.tx.clone(),
        )));
        let mut tasks = Tasks::default();
        loop {
            tasks.absorb(&mut self.fresh);
            let heard = tokio::select! {
                note = inbox.recv() => Some(note),
                () = tasks.finished() => None,
            };
            match heard {
                Some(Some(note)) => self.note(note).await,
                Some(None) => break,
                None => {}
            }
        }
    }

    async fn note(&mut self, note: Note) {
        match note {
            Note::Event(account, event) => self.handle(account, event),
            Note::Accounts(wanted) => self.follow(wanted).await,
            Note::Outbox => self.look_at_outbox().await,
        }
    }

    fn every(&self, account: &AccountId) -> Duration {
        self.every.get(account).copied().unwrap_or(FALLBACK)
    }

    /// Move one account's link by `event` and do what that asks.
    fn handle(&mut self, account: AccountId, event: Event) {
        let Some(link) = self.links.get(&account).cloned() else {
            return;
        };
        if event == Event::Start(Trigger::Poll) && self.every(&account) == MANUALLY {
            return;
        }
        // Where a `mailo watch` runs, the timers and the server's pushes are its to answer.
        match verdict(self.host.schedule(), &link, &event) {
            Verdict::Run => {}
            Verdict::Defer => {
                self.defer(account.clone());
                self.reconcile_watch(&account, &link);
                return;
            }
            Verdict::Drop => {
                self.reconcile_watch(&account, &link);
                return;
            }
        }
        // What the live watch says about being connected is remembered whatever the link is
        // doing, because a link that is not current has nothing to apply it to yet.
        if let Event::Live(live) = &event
            && self.held.lives.watching(&account)
        {
            self.held.lives.remember(account.clone(), *live);
        }
        self.held.lives.dirty.heard(account.clone(), &link, &event);
        let now = self.host.clock().now();
        let (next, effects) = fetch::step(&link, event.clone(), now, self.every(&account));
        if next != link {
            self.links.insert(account.clone(), next.clone());
            self.host
                .changed(Change::Link(account.clone(), next.clone()));
        }
        let look = match event {
            Event::Start(Trigger::Manual) => Look::Everything,
            _ => Look::Due,
        };
        for effect in effects {
            self.effect(account.clone(), effect, look, now);
        }
        self.after(account, &link, &next, &event);
    }

    /// A poll or wake that was left to a watch is asked again in an interval, when the watch may
    /// be gone. One ask at a time: a later one replaces it.
    fn defer(&mut self, account: AccountId) {
        let generation = self.held.wakes.next(&account);
        let wakes = self.held.wakes.clone();
        let tx = self.tx.clone();
        let wait = self.every(&account);
        let clock = self.host.clock();
        self.fresh.push(Box::pin(async move {
            clock.sleep(wait).await;
            if wakes.current(&account, generation) {
                tell(&tx, Note::Event(account, Event::Start(Trigger::Poll)));
            }
        }));
    }

    /// What a step sets going besides its effects: the live watch, and a start that was waiting.
    fn after(&mut self, account: AccountId, was: &Link, next: &Link, event: &Event) {
        if was.is_busy() && !next.is_busy() {
            self.held.lives.passed(&account);
            self.follow_with_contacts(account.clone());
        }
        if std::mem::discriminant(was.resting()) != std::mem::discriminant(next.resting()) {
            self.reconcile_watch(&account, next);
        }
        // A start that found the pass running is made now that it has finished.
        let owed = self
            .held
            .lives
            .dirty
            .settled(account.clone(), was, next, event);
        if let Some(trigger) = owed {
            self.handle(account, Event::Start(trigger));
            return;
        }
        // A link that has just become current takes the watch's word for how it is kept up to
        // date, which a link that was fresh, waiting or syncing could not hold.
        if let Link::Current { live, .. } = next {
            let said = self.held.lives.said(&account);
            if *live != said {
                self.handle(account, Event::Live(said));
            }
        }
    }

    /// Contacts have no timer of their own: they are looked at as a pass ends, so whatever
    /// keeps mail from being fetched here keeps them from it too.
    fn follow_with_contacts(&mut self, account: AccountId) {
        let running = self.held.contacts.clone();
        if !lock(&running).insert(account.clone()) {
            return;
        }
        let host = self.host.clone();
        self.fresh.push(Box::pin(async move {
            host.contacts(account.clone()).await;
            lock(&running).remove(&account);
        }));
    }

    /// Start or stop `account`'s live watch to match `link`.
    fn reconcile_watch(&mut self, account: &AccountId, link: &Link) {
        let daemon = self.host.daemon();
        match self.held.lives.reconcile(account, link, daemon) {
            Action::Start => {
                let (stop, passes) = self.held.lives.begin(account);
                let timing = self.host.timing();
                self.fresh.push(Box::pin(keep(Keeping {
                    host: self.host.clone(),
                    account: account.clone(),
                    tx: self.tx.clone(),
                    stop,
                    passes,
                    first: timing.first,
                    retry: timing.retry,
                })));
            }
            // Its last word no longer holds: back on the timer.
            Action::Stop => self.handle(account.clone(), Event::Live(Live::Polling)),
            Action::Keep => {}
        }
    }

    fn effect(&mut self, account: AccountId, effect: Effect, look: Look, now: Timestamp) {
        match effect {
            Effect::RunPass => {
                self.held.lives.dirty.began(account.clone(), look);
                let cancel = self.held.root.child_token();
                self.held.cancels.insert(account.clone(), cancel.clone());
                self.fresh.push(Box::pin(run_pass(Running {
                    host: self.host.clone(),
                    generation: self.held.passes.next(&account),
                    generations: self.held.passes.clone(),
                    tx: self.tx.clone(),
                    cancel,
                    look,
                    account,
                })));
            }
            Effect::CancelPass => {
                // What the pass says from here on is about a pass that no longer counts.
                self.held.passes.next(&account);
                if let Some(cancel) = self.held.cancels.remove(&account) {
                    cancel.cancel();
                }
            }
            Effect::WakeAt(at) => {
                let generation = self.held.wakes.next(&account);
                let wakes = self.held.wakes.clone();
                let tx = self.tx.clone();
                let wait = delay(at, now);
                let clock = self.host.clock();
                self.fresh.push(Box::pin(async move {
                    clock.sleep(wait).await;
                    if wakes.current(&account, generation) {
                        tell(&tx, Note::Event(account, Event::Tick));
                    }
                }));
            }
        }
    }

    /// The accounts changed: give new ones a link, drop gone ones with their pass, and keep each
    /// one's interval. Then see which can be pushed to, which a pass may have just learned.
    async fn follow(&mut self, wanted: Vec<(AccountId, Duration)>) {
        self.every = wanted.iter().cloned().collect();
        let known = self.links.keys().cloned().collect();
        let changes = reconcile(&known, &wanted);
        let now = self.host.clock().now();
        for account in changes.removed {
            if let Some(cancel) = self.held.cancels.remove(&account) {
                cancel.cancel();
            }
            self.held.passes.forget(&account);
            self.held.wakes.forget(&account);
            self.held.lives.forget(&account);
            self.outbox.forget(&account);
            self.links.remove(&account);
            self.host.changed(Change::Gone(account));
        }
        self.held.lives.pushers = self.host.pushers().await.into_iter().collect();
        for account in changes.added {
            let link = probe(&self.store, &account, now).await;
            self.links.insert(account.clone(), link.clone());
            self.host.changed(Change::Link(account.clone(), link));
            self.handle(account, Event::Start(Trigger::Poll));
        }
        let all: Vec<(AccountId, Link)> = self
            .links
            .iter()
            .map(|(id, link)| (id.clone(), link.clone()))
            .collect();
        for (account, link) in all {
            self.reconcile_watch(&account, &link);
        }
        self.look_at_outbox().await;
    }
}

/// What a pass needs that the scheduler owns.
struct Running {
    host: Arc<dyn Host>,
    account: AccountId,
    generation: u64,
    generations: Generations,
    tx: UnboundedSender<Note>,
    cancel: CancellationToken,
    look: Look,
}

/// Run the pass, sending its progress and then its end to the scheduler.
///
/// Waits for a folder of the same account that is being fetched, because the two write the same
/// rows.
async fn run_pass(running: Running) {
    let Running {
        host,
        account,
        generation,
        generations,
        tx,
        cancel,
        look,
    } = running;
    while host.folder_in_flight(&account) {
        host.clock().sleep(POLITE).await;
    }
    let (progress, mut said) = tokio::sync::mpsc::unbounded_channel::<Event>();
    let call = PassCall {
        account: account.clone(),
        started: host.clock().now(),
        wanted: host.wanted(),
        look,
        cancel,
        progress,
    };
    let running = host.pass(call);
    let forward = async {
        // Ends when the pass drops its sender, which is when it has said everything.
        while let Some(event) = said.recv().await {
            if generations.current(&account, generation) {
                tell(&tx, Note::Event(account.clone(), event));
            }
        }
    };
    let (ended, ()) = tokio::join!(running, forward);
    if generations.current(&account, generation) {
        tell(&tx, Note::Event(account, ended));
    }
}

#[cfg(test)]
mod tests;
