//! The [`Client`]: who holds the store, reads what its callers ask for, and reads it again when
//! the store changes.
//!
//! # Tasks
//!
//! None of them a caller's, and every one on the runtime the client was given; the client starts
//! no thread and no runtime. A tracker holds them, and a stop waits for it.
//!
//! - **Readings**: one for each value that went stale, started when it did. A value is read by at
//!   most one task at a time; one that goes stale while it is read is read again when that
//!   reading ends. So the readings are never more than the values held, however many commits a
//!   sync makes. How many run at once is the store's pool of readers.
//! - **Changes** hears every commit the store makes ([`mail_store::Store::subscribe`]), gathers
//!   the ones that come together, and marks stale every value that reads what they touched. A
//!   listener that fell behind the commits takes everything as changed.
//! - **Act** applies [`Act`]s, one at a time, in the order they were given: the only one that
//!   waits on the store's writer.
//! - **Clock** marks stale what reads the clock when a snooze ends (`clock`).
//!
//! Once a caller asks for mail to be fetched ([`Client::fetch`]), the scheduler that fetches it
//! is one more task (`fetch`), and a stop ends it and waits for the passes it started.
//!
//! Other processes' commits (a `mailo watch`'s, the command line's) are heard on the same channel
//! ([`mail_store::Store::hear_others`]), so no commit goes unheard.

use crate::client::act::{Act, Ticket};
use crate::client::fetch::{Fetched, Fetcher, Seams};
use crate::client::live::{BoxFuture, Entry, Job, Live, Query};
use crate::client::{Changed, Watch};
use crate::fetch::Event;
use crate::mail::Clock;
use crate::runtime::Logged;
use futures_util::FutureExt as _;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::MailboxRef;
use mail_store::{Checkpoint, Store, Topics};
use parking_lot::Mutex;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// How long the change thread waits for more commits after one before it marks anything stale:
/// a sync commits every few hundred messages, and one recount for a burst is enough.
const GATHER: Duration = Duration::from_millis(30);

/// The longest a commit waits to be acted on while more keep coming.
const AT_MOST: Duration = Duration::from_millis(150);

/// How a [`Client`] is made.
#[derive(Clone)]
pub struct ClientConfig {
    /// The program's runtime: what fetching runs on, and what servers are reached on when the
    /// program has not said otherwise. A client starts none of its own.
    pub runtime: tokio::runtime::Handle,
    /// What time it is, for what reads the clock (a snooze ending, a scheduled send).
    pub clock: Clock,
    /// The time a test moves by hand, for a client built by [`ClientConfig::paused`].
    #[cfg(feature = "testing")]
    paused: Option<Arc<Mutex<Timestamp>>>,
}

impl ClientConfig {
    /// A client's config on the system's clock, running on `runtime`.
    pub fn new(runtime: tokio::runtime::Handle) -> Self {
        Self {
            runtime,
            clock: Clock::system(),
            #[cfg(feature = "testing")]
            paused: None,
        }
    }
}

#[cfg(feature = "testing")]
impl ClientConfig {
    /// A client's config whose time stands still at `at` until [`Client::advance`] moves it: the
    /// clock says that time on every thread, and `runtime`, the test's own on tokio's paused
    /// time and driven by the test ([`crate::client::testing::paused_runtime`]), advances only as the
    /// client does. A test that waits for time to pass says `advance` rather than sleeping.
    pub fn paused(at: Timestamp, runtime: tokio::runtime::Handle) -> Self {
        let now = Arc::new(Mutex::new(at));
        let told = now.clone();
        Self {
            clock: Clock::following(move || *told.lock()),
            paused: Some(now),
            ..Self::new(runtime)
        }
    }
}

/// How many times the runtime is turned after [`Client::advance`] moves its time: for what the
/// time released (a timer, the task it wakes, a read that task asked the store for, the task that
/// read wakes) to have run.
#[cfg(feature = "testing")]
const SETTLE: usize = 16;

impl std::fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConfig").finish_non_exhaustive()
    }
}

/// Mail as values, read and kept read. Clone it freely: every clone is the same client, and one
/// process needs only one.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

/// A client that does not keep the client going: for what the client itself holds (the seams it
/// fetches through). A closure the client owns that held a [`Client`] would be an `Arc` cycle:
/// the client's tasks would never be told to stop. Hold this and [`upgrade`](Self::upgrade) it
/// for the length of one call.
#[derive(Clone)]
pub struct WeakClient(Weak<Inner>);

impl std::fmt::Debug for WeakClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WeakClient")
    }
}

impl WeakClient {
    /// The client, if some other holder still has it.
    pub fn upgrade(&self) -> Option<Client> {
        self.0.upgrade().map(Client)
    }
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Client")
    }
}

/// The client, with the tasks it started: stopped when the last clone goes.
struct Inner {
    shared: Arc<Shared>,
}

/// What the client's tasks share.
pub(crate) struct Shared {
    store: Arc<Store>,
    clock: parking_lot::RwLock<Clock>,
    /// Every value held, by its query.
    registry: Mutex<Registry>,
    /// Values being read or about to be: none is a client at rest.
    busy: AtomicUsize,
    /// Cancelled by a stop: ends every task but the act task, which ends once what it was given
    /// is applied.
    pub(crate) stop: CancellationToken,
    /// One more each time values were marked stale.
    moved: tokio::sync::watch::Sender<u64>,
    /// The same, for each set of parts a caller asked to hear alone: one more only when what was
    /// marked stale touches them ([`Client::moved_for`]).
    moved_for: Mutex<Vec<(Watch, tokio::sync::watch::Sender<u64>)>>,
    /// Where commands go to be applied; `None` once stopping.
    acts: Mutex<Option<mpsc::UnboundedSender<Asked>>>,
    /// Fetching, once a caller asked for it.
    fetcher: OnceLock<Fetcher>,
    /// Every task of the client, and every pass, watch and folder fetch fetching started: what a
    /// stop waits on.
    pub(crate) tracker: TaskTracker,
    /// The program's runtime, which every task is on.
    pub(crate) runtime: tokio::runtime::Handle,
    /// Wakes the clock task to find its next moment again.
    clock_poked: Notify,
    /// How servers are reached, once the program says (`net`).
    pub(crate) reach: OnceLock<crate::client::net::Reach>,
    /// What the window is about to read and fetching itself: the client's, handed to each pass
    /// it runs and to the folders it fetches ([`Client::wanted`]).
    pub(crate) wanted: crate::wanted::Wanted,
    /// What callers keep with the client, one value of each type ([`Client::local`]).
    pub(crate) locals: Mutex<std::collections::HashMap<std::any::TypeId, LocalValue>>,
    /// The [`Mail`](crate::Mail) `reach` last made, and when (`Net::mail`).
    pub(crate) mail: Mutex<Option<(Timestamp, crate::Mail)>>,
    /// How a test moves this client's time by hand ([`Client::advance`]); `None` for a client on a
    /// real clock.
    #[cfg(feature = "testing")]
    paused: Option<Arc<Mutex<Timestamp>>>,
}

/// A value a caller keeps with a client ([`Client::local`]).
pub(crate) type LocalValue = Arc<dyn std::any::Any + Send + Sync>;

/// A change to make in the store, and the telling of what it did, ready to run on the act task.
type Asked = Box<dyn FnOnce(Arc<Store>) -> BoxFuture<'static, ()> + Send>;

/// The values held of one type of query, found by [`Query::bucket`] and then by equality: a
/// query is asked with what it reads (filters, accounts), which need not hash.
type Held<Q> = HashMap<u64, Vec<(Q, Weak<Entry<Q>>)>>;

#[derive(Default)]
struct Registry {
    /// Each type of query's [`Held`].
    by_query: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    /// Every value, whatever its query, for the change task to go through.
    every: Vec<Weak<dyn Job>>,
}

impl Client {
    /// The client over `store`, its tasks started on `config.runtime`.
    pub fn open(store: Arc<Store>, config: ClientConfig) -> Client {
        let heard = store.subscribe();
        #[cfg_attr(
            not(feature = "testing"),
            expect(unused_mut, reason = "only a test build changes it")
        )]
        let mut made = Shared::new(store, config.clock, config.runtime);
        #[cfg(feature = "testing")]
        {
            made.paused = config.paused;
        }
        let shared = Arc::new(made);
        shared.task(|shared| shared.hear(heard));
        // Another process's commits (a `mailo watch` storing mail, the command line filing it)
        // are told on the same channel as this one's, for as long as the client runs.
        shared.task(|shared| async move {
            let _hearing = shared.store.hear_others().await;
            shared.stop.cancelled().await;
        });
        let (tx, asked) = mpsc::unbounded_channel::<Asked>();
        *shared.acts.lock() = Some(tx);
        shared.task(|shared| shared.apply_acts(asked));
        // A log left large by an earlier run is cut down here, in a task of the client's own
        // rather than the caller's: `open` is called while the window is coming up, and a
        // truncate waits for every reader to finish.
        shared.task(|shared| async move {
            shared
                .store
                .checkpoint(Checkpoint::Truncate)
                .await
                .or_log("the log could not be cut down at start");
        });
        crate::client::clock::start(&shared);
        Client(Arc::new(Inner { shared }))
    }

    /// What `query` answers now, read here and not kept: for a caller that needs the answer at
    /// once, and once.
    pub async fn read<Q: Query>(&self, query: Q) -> Result<Q::Output, crate::client::ClientError> {
        self.on_runtime(async move |client| {
            let shared = &client.0.shared;
            let mut read = shared.store.read().await?;
            query.run(&mut read, shared.now()).await
        })
        .await
    }

    /// `work` over this client, run as a task of its runtime, and its answer.
    ///
    /// Every call that reads or writes the store runs here and not in its caller's future. The
    /// caller may be a window's, polled only as it draws: a snapshot or the writer held across
    /// its frames would keep the store from everyone else, and a caller that stops waiting (a
    /// page closed) would undo a write half made. A stop waits for it as for every task of the
    /// client. A caller that reads the store itself ([`Client::source`])
    /// reads it in here.
    pub async fn on_runtime<T, F>(&self, work: impl FnOnce(Client) -> F) -> T
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let shared = &self.0.shared;
        match shared
            .tracker
            .spawn_on(work(self.clone()), &shared.runtime)
            .await
        {
            Ok(answer) => answer,
            Err(failed) => match failed.try_into_panic() {
                Ok(panicked) => std::panic::resume_unwind(panicked),
                // Cancelled: the runtime is gone, and whoever would have been told with it.
                Err(_) => std::future::pending().await,
            },
        }
    }

    /// The value `query` answers, kept read. Never reads the store here: a value someone already
    /// holds is handed over as it stands, and a new one is queued to be read.
    pub fn live<Q: Query>(&self, query: Q) -> Live<Q::Output> {
        let shared = &self.0.shared;
        let (entry, fresh) = {
            let mut registry = shared.registry.lock();
            let held = registry
                .by_query
                .entry(TypeId::of::<Q>())
                .or_insert_with(|| Box::new(Held::<Q>::new()))
                .downcast_mut::<Held<Q>>()
                .expect("each type of query has a map of its own type");
            let bucket = query.bucket();
            let found = held
                .get(&bucket)
                .into_iter()
                .flatten()
                .find(|(asked, _)| *asked == query)
                .and_then(|(_, entry)| entry.upgrade());
            match found {
                Some(entry) => (entry, false),
                None => {
                    let entry = Entry::new(query.clone());
                    held.entry(bucket)
                        .or_default()
                        .retain(|(_, entry)| entry.strong_count() > 0);
                    held.entry(bucket)
                        .or_default()
                        .push((query, Arc::downgrade(&entry)));
                    // Values nobody holds any more are let go of as the map doubles, so the cost
                    // of finding them is paid once for every one made.
                    if held.len().is_power_of_two() {
                        held.retain(|_, bucket| {
                            bucket.retain(|(_, entry)| entry.strong_count() > 0);
                            !bucket.is_empty()
                        });
                    }
                    let job: Arc<dyn Job> = entry.clone();
                    registry.every.push(Arc::downgrade(&job));
                    (entry, true)
                }
            }
        };
        let live = entry.live();
        if fresh {
            shared.enqueue(Arc::downgrade(&(entry as Arc<dyn Job>)));
        }
        live
    }

    /// Read `queries` before anyone asks, so the first to ask finds them read. Kept for as long as
    /// the [`Live`]s returned are.
    pub fn prime<Q: Query>(&self, queries: impl IntoIterator<Item = Q>) -> Vec<Live<Q::Output>> {
        queries.into_iter().map(|query| self.live(query)).collect()
    }

    /// Apply `command`, in order after every command given before it. Never waits on the store:
    /// the ticket says what was done once it has been.
    pub fn act<A: Act>(&self, command: A) -> Ticket<A::Done> {
        let (said, ticket) = Ticket::new();
        let shared = &self.0.shared;
        if let Some(acts) = shared.acts.lock().as_ref() {
            let asked_at = shared.now();
            let job: Asked = Box::new(move |store| {
                Box::pin(async move {
                    let acted = crate::client::act::apply(&store, command, asked_at).await;
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "whoever asked may have stopped waiting; the change is made all the same"
                    )]
                    let _ = said.send(acted);
                })
            });
            // A task that has gone leaves the ticket unanswered, which says the command was
            // not done.
            if acts.send(job).is_err() {
                log::error!("a change was not made: the task that makes them has stopped");
            }
        }
        ticket
    }

    /// Mark stale every value that reads any of what `changed` says moved, as a commit that
    /// touched them would. What a timer says when the clock moves past something a value counts
    /// ([`Changed::clock`]).
    pub fn invalidate(&self, changed: Changed) {
        self.0.shared.invalidate(changed);
    }

    /// Told each time the store has changed: for what still reads the store itself rather than
    /// through a [`Live`], to read again. Commits that come together are told once.
    pub fn moved(&self) -> tokio::sync::watch::Receiver<u64> {
        self.0.shared.moved.subscribe()
    }

    /// [`Client::moved`], told only when the store moved in something that touches `watch`: for
    /// what reads the store itself and reads only that, so a burst of arriving mail does not read
    /// again what is about accounts, or keys, or rules.
    pub fn moved_for(&self, watch: Watch) -> tokio::sync::watch::Receiver<u64> {
        let mut held = self.0.shared.moved_for.lock();
        if let Some((_, told)) = held.iter().find(|(wanted, _)| *wanted == watch) {
            return told.subscribe();
        }
        let told = tokio::sync::watch::Sender::new(0);
        let heard = told.subscribe();
        held.push((watch, told));
        heard
    }

    /// Read by `clock` from now on, and read again what reads the clock: for a caller whose
    /// time is not the system's, as a test's that jumps a day ahead.
    pub fn set_clock(&self, clock: Clock) {
        *self.0.shared.clock.write() = clock;
        self.0.shared.invalidate(Changed::clock());
    }

    /// The next moment what reads the clock reads differently: a snooze ending. The client marks
    /// it stale then, at its clock's time; a caller whose time moves otherwise (a test's virtual
    /// clock) waits for it and says so ([`Client::set_clock`], [`Client::invalidate`]).
    pub async fn next_clock(&self) -> Option<Timestamp> {
        self.on_runtime(async move |client| {
            let shared = &client.0.shared;
            crate::client::clock::next(shared.store(), shared.now()).await
        })
        .await
    }

    /// The clock the client reads and times its waits by ([`Client::set_clock`]).
    pub(crate) fn clock(&self) -> Clock {
        self.0.shared.clock()
    }

    /// The store, for what the client calls on its callers' behalf (`calls`).
    pub(crate) fn store(&self) -> &Store {
        &self.0.shared.store
    }

    /// The store, for a test's double at a seam to keep what a server would have given: never
    /// in the program, which has no `testing`.
    #[cfg(feature = "testing")]
    pub fn store_for_test(&self) -> Arc<Store> {
        self.store_arc()
    }

    /// What this client's window is about to read and fetching itself. A body pass run for this
    /// client fetches the conversations asked for first, and leaves out the messages claimed.
    pub fn wanted(&self) -> &crate::wanted::Wanted {
        &self.0.shared.wanted
    }

    #[cfg(test)]
    pub(crate) fn config_dir(&self) -> Option<std::path::PathBuf> {
        self.0.shared.config_dir()
    }

    /// The one `T` kept with this client, made by `T::default()` the first time it is asked for.
    ///
    /// A per-client type map, not a global: the values live in this client's `Shared`, so two
    /// clients never see each other's. Public because the window's crates keep their state with the
    /// client they were given.
    ///
    /// For state that belongs to whoever holds the client (a window's record of the drafts it
    /// has written) and would otherwise be a process-wide static: two clients each have their own,
    /// and a value is dropped with its client.
    pub fn local<T: Default + Send + Sync + 'static>(&self) -> Arc<T> {
        let mut kept = self.0.shared.locals.lock();
        let value = kept
            .entry(std::any::TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()))
            .clone();
        value
            .downcast::<T>()
            .unwrap_or_else(|_| unreachable!("a value is kept under its own type"))
    }

    pub(crate) fn shared_mail(&self) -> crate::Mail {
        self.0.shared.mail()
    }

    pub(crate) fn reached(&self) -> &OnceLock<crate::client::net::Reach> {
        &self.0.shared.reach
    }

    /// The program's runtime, which this client was handed.
    pub(crate) fn runtime(&self) -> &tokio::runtime::Handle {
        &self.0.shared.runtime
    }

    pub(crate) fn store_arc(&self) -> Arc<Store> {
        self.0.shared.store.clone()
    }

    /// Start `work` as a task of the client, on its runtime ([`Shared::task`]). It is handed
    /// what the client's tasks share and no clone of the client, so it does not keep the client
    /// going: the last clone to go still stops it, and waits for this.
    pub(crate) fn task<F>(&self, work: impl FnOnce(Arc<Shared>) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.0.shared.task(work);
    }

    /// Whether nothing is waiting to be read or being read.
    pub fn idle(&self) -> bool {
        self.0.shared.busy.load(Ordering::Acquire) == 0
    }

    /// A handle that does not keep this client's threads from stopping ([`WeakClient`]).
    pub fn downgrade(&self) -> WeakClient {
        WeakClient(Arc::downgrade(&self.0))
    }

    /// Fetch mail: every account's link, polled, pushed to and fetched on request by the one
    /// scheduler, reaching the servers through `seams`. Started once; a later call changes
    /// nothing, so the seams are those of the first window to ask and any later window's are
    /// dropped. The scheduler is a task on the client's runtime, until the client stops.
    pub fn fetch(&self, seams: Seams) {
        let shared = &self.0.shared;
        // Asking reads nothing: the accounts are found by the fetching task ([`Fetcher::begin`]),
        // so this is safe to call from the window's own thread.
        if shared.fetcher.set(Fetcher::new(seams)).is_err() {
            return;
        }
        shared.task(|shared| async move {
            tokio::select! {
                () = crate::client::fetch::run(shared.clone()) => {}
                () = shared.stop.cancelled() => {}
            }
            // Stopped: the scheduler is dropped, and with it the token of each running pass,
            // which ends the pass; a stop waits for the passes and watches to have ended.
        });
    }

    /// Move a paused client's time forward by `by` and let what that releases run: the clock says
    /// the later time everywhere, the client's clock task looks again, and the runtime the
    /// client was given is moved by `by` on its paused time, so each timer due in that span fires.
    /// Returns once the runtime has been turned enough times for what those timers started to
    /// have run; work a caller's own thread does (a pass held by a gate, say) is the caller's to
    /// wait for.
    ///
    /// # Panics
    /// When the client was not built on [`ClientConfig::paused`].
    #[cfg(feature = "testing")]
    pub fn advance(&self, by: Duration) {
        let shared = &self.0.shared;
        let now = shared
            .paused
            .as_ref()
            .expect("only a client built on ClientConfig::paused has time to move");
        {
            let mut now = now.lock();
            *now += by;
        }
        shared.clock_poked.notify_one();
        let (done, finished) = std::sync::mpsc::channel::<()>();
        shared.runtime.spawn(async move {
            tokio::time::advance(by).await;
            for _ in 0..SETTLE {
                tokio::task::yield_now().await;
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "a no-op that cannot panic; awaiting it lets the blocking pool's work settle"
                )]
                let _ = tokio::task::spawn_blocking(|| {}).await;
            }
            #[expect(
                clippy::let_underscore_must_use,
                reason = "fails only when `advance` stopped waiting, as the runtime is gone"
            )]
            let _ = done.send(());
        });
        #[expect(
            clippy::let_underscore_must_use,
            reason = "ends early when the runtime is gone, which drops the sender"
        )]
        let _ = finished.recv();
    }

    /// Where every account's fetching stands, told each time it moves; `None` until
    /// [`Client::fetch`].
    pub fn fetched(&self) -> Option<tokio::sync::watch::Receiver<Arc<Fetched>>> {
        self.0.shared.fetcher().map(Fetcher::fetched)
    }

    /// Tell `account`'s link that `event` happened: a pass asked for, a credential replaced.
    /// Never waits; nothing before [`Client::fetch`].
    pub fn tell(&self, account: AccountId, event: Event) {
        if let Some(fetcher) = self.0.shared.fetcher() {
            fetcher.tell(account, event);
        }
    }

    /// A folder's place was chosen: fetch it now, unless it was a moment ago or a pass is
    /// running on its account.
    pub fn open_folder(&self, mailbox: MailboxRef) {
        let shared = &self.0.shared;
        if let Some(fetcher) = shared.fetcher() {
            fetcher.open_folder(mailbox, shared.now());
        }
    }

    /// Every folder fetched on opening is fetched again the next time it is opened.
    pub fn forget_folders(&self) {
        let shared = &self.0.shared;
        if let Some(fetcher) = shared.fetcher() {
            fetcher.forget_folders(shared.now());
        }
    }

    /// Stop the client's tasks, waiting at most `within` for them: a value being read is let
    /// finish and its answer thrown away, and nothing waiting is read. Every clone of this client
    /// stops with it.
    pub fn shutdown(self, within: Duration) {
        self.0.stop(within);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop(Duration::from_millis(500));
    }
}

impl Inner {
    fn stop(&self, within: Duration) {
        // Nothing more is taken; what was given is still applied.
        self.shared.acts.lock().take();
        self.shared.stop.cancel();
        self.shared.tracker.close();
        // What the passes stored is committed before the client is: they end once cancelled, and
        // the tracker is empty when the tasks and the last pass have ended. Then what the last
        // changes wrote is folded back into the database. Passive, because this runs on the
        // quitting thread: it never waits on a reader something else still holds, and a log it
        // leaves large is cut down at the next start.
        let (done, ended) = std::sync::mpsc::channel::<()>();
        let tracker = self.shared.tracker.clone();
        let store = self.shared.store.clone();
        self.shared.runtime.spawn(async move {
            tracker.wait().await;
            store
                .checkpoint(Checkpoint::Passive)
                .await
                .or_log("the log could not be folded back at quit");
            #[expect(
                clippy::let_underscore_must_use,
                reason = "its receiver is gone only once the deadline has passed"
            )]
            let _ = done.send(());
        });
        #[expect(
            clippy::let_underscore_must_use,
            reason = "its only outcomes are the task's send, the runtime gone (which drops the task and its sender), and the deadline"
        )]
        // Real time, whatever the client's clock says: these are real tasks ending.
        let _ = ended.recv_timeout(within);
    }
}

/// Run `work` and say what it came to: `None` when it panicked, which is logged. A task that
/// lets a panic unwind is gone for good, and what it did (applying the person's changes, hearing
/// commits) stops without a word, so each pass of the client's loops is run through this and the
/// next one goes on. A caller of the client that has words of its own for a call that broke
/// waits for it through this too: a panic in the client's task comes out in the caller's.
pub async fn survive<T>(what: &str, work: impl Future<Output = T>) -> Option<T> {
    match std::panic::AssertUnwindSafe(work).catch_unwind().await {
        Ok(done) => Some(done),
        Err(panicked) => {
            log::error!(
                "{what} panicked: {}",
                crate::client::live::panic_text(panicked.as_ref())
            );
            None
        }
    }
}

impl Shared {
    fn new(store: Arc<Store>, clock: Clock, runtime: tokio::runtime::Handle) -> Self {
        Self {
            store,
            clock: parking_lot::RwLock::new(clock),
            registry: Mutex::new(Registry::default()),
            busy: AtomicUsize::new(0),
            stop: CancellationToken::new(),
            moved: tokio::sync::watch::Sender::new(0),
            moved_for: Mutex::new(Vec::new()),
            acts: Mutex::new(None),
            fetcher: OnceLock::new(),
            tracker: TaskTracker::new(),
            runtime,
            clock_poked: Notify::new(),
            reach: OnceLock::new(),
            wanted: crate::wanted::Wanted::default(),
            locals: Mutex::new(std::collections::HashMap::new()),
            mail: Mutex::new(None),
            #[cfg(feature = "testing")]
            paused: None,
        }
    }

    /// Start `work` as a task of the client, on its runtime.
    pub(crate) fn task<F>(self: &Arc<Self>, work: impl FnOnce(Arc<Shared>) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.tracker.spawn_on(work(self.clone()), &self.runtime);
    }

    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    pub(crate) fn store_arc(&self) -> Arc<Store> {
        self.store.clone()
    }

    /// Wait up to `wait`, or until the clock task is told to look again, or the client stops.
    /// `wait` is worked out from the client's clock; the wait is on the runtime's time, and a
    /// clock a test moves by hand tells the task to look again ([`Client::advance`]) rather than
    /// being waited out.
    pub(crate) async fn clock_sleep(&self, wait: Duration) {
        tokio::select! {
            () = self.stop.cancelled() => {}
            () = self.clock_poked.notified() => {}
            () = tokio::time::sleep(wait) => {}
        }
    }

    pub(crate) fn fetcher(&self) -> Option<&Fetcher> {
        self.fetcher.get()
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stop.is_cancelled()
    }

    pub(crate) fn now(&self) -> Timestamp {
        self.clock.read().now()
    }

    /// The clock the client reads and times its waits by now (another after [`Client::set_clock`]).
    pub(crate) fn clock(&self) -> Clock {
        self.clock.read().clone()
    }

    /// Read `job` in a task of the client's, already marked as queued, and again for as long as it
    /// goes stale while it is read.
    fn enqueue(self: &Arc<Self>, job: Weak<dyn Job>) {
        self.busy.fetch_add(1, Ordering::AcqRel);
        self.task(|shared| async move {
            // A value nobody holds any more is not read.
            while let Some(job) = job.upgrade()
                && !shared.stopping()
                && job.run(&shared.store, shared.now()).await
            {}
            shared.busy.fetch_sub(1, Ordering::AcqRel);
        });
    }

    /// Mark stale every value held that reads any of what `changed` says moved.
    pub(crate) fn invalidate(self: &Arc<Self>, changed: Changed) {
        if let Some(fetcher) = self.fetcher() {
            if changed.touches(Watch::ACCOUNTS) {
                self.task(|shared| async move {
                    if let Some(fetcher) = shared.fetcher() {
                        fetcher
                            .accounts(shared.config_dir().as_deref(), &shared.store)
                            .await;
                    }
                });
            }
            if changed.touches(Watch::OUTBOX) {
                fetcher.outbox_moved();
            }
        }
        if changed.touches(crate::client::clock::MOVES) {
            self.clock_poked.notify_one();
        }
        self.moved.send_modify(|moved| *moved += 1);
        for (wanted, told) in self.moved_for.lock().iter() {
            if changed.touches(*wanted) {
                told.send_modify(|moved| *moved += 1);
            }
        }
        let stale: Vec<Arc<dyn Job>> = {
            let mut registry = self.registry.lock();
            registry.every.retain(|job| job.strong_count() > 0);
            registry
                .every
                .iter()
                .filter_map(Weak::upgrade)
                .filter(|job| job.reads(&changed))
                .collect()
        };
        for job in stale {
            if job.stale() {
                self.enqueue(Arc::downgrade(&job));
            }
        }
    }

    /// The act task: apply each command given, in order, until the client stops taking them.
    /// Every command given is applied, even once the client is stopping: a change the person made
    /// is not dropped because the caller stopped the client after it. A command that panics
    /// leaves its ticket unanswered (what it held to answer with is dropped as it unwinds), which
    /// says it was not done, and the next one runs.
    async fn apply_acts(self: Arc<Self>, mut asked: mpsc::UnboundedReceiver<Asked>) {
        while let Some(job) = asked.recv().await {
            survive("a change", job(self.store.clone())).await;
        }
    }

    /// The change task: hear each commit, gather the ones that come together, and mark stale
    /// what reads what they touched.
    async fn hear(self: Arc<Self>, mut heard: broadcast::Receiver<Topics>) {
        loop {
            let first = tokio::select! {
                () = self.stop.cancelled() => return,
                got = heard.recv() => got,
            };
            let Some(mut changed) = changed_by(first) else {
                return;
            };
            // Timed by the client's clock, so a burst that goes on is cut at `AT_MOST` of it; the
            // wait for the next commit is on the runtime's, as the commits are.
            let until = self.now() + AT_MOST;
            loop {
                // Past `until` the span is negative, which is none left.
                let left =
                    Duration::try_from(until.duration_since(self.now())).unwrap_or(Duration::ZERO);
                let next = tokio::time::timeout(GATHER.min(left), heard.recv()).await;
                match next {
                    Err(_elapsed) => break,
                    Ok(received) => {
                        let Some(more) = changed_by(received) else {
                            self.invalidate(changed);
                            return;
                        };
                        changed = changed.and(more);
                        if left.is_zero() {
                            break;
                        }
                    }
                }
            }
            self.invalidate(changed);
        }
    }
}

/// What a commit heard says moved: the commit's own topics, or everything for a listener that
/// fell behind the commits. `None` once the store is gone.
fn changed_by(received: Result<Topics, RecvError>) -> Option<Changed> {
    match received {
        Ok(topics) => Some(Changed::from(topics)),
        Err(RecvError::Lagged(_)) => Some(Changed::everything()),
        Err(RecvError::Closed) => None,
    }
}
