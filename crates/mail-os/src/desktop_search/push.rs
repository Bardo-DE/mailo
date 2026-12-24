//! The pusher: what is sent to the router's index, and when.
//!
//! What is pushed is [`mail_core::findable`]'s, as [`IndexEntry`]s. Only the window pushes:
//! `mailo intents` is started for one request and gone, while the window is open for as long as
//! the person reads mail, and the router finds a running app's entries only while it runs.
//!
//! - **At the start**, and whenever the router comes onto the bus (`NameOwnerChanged`): `Reset`
//!   with a fresh epoch, then everything, in batches of at most [`BATCH`].
//! - **When the store is written to** (`Store::subscribe`, which says each commit this process
//!   makes, a sync's and the window's own, and what `Store::hear_others` says another process
//!   made): what moved since the last push, upserts and removals, at most one push every
//!   [`EVERY`], so a sync's burst of commits is one push.
//! - **When the router refuses a push as `Malformed`**: it has a new epoch or none (it restarted,
//!   or marked mail stale), so `Reset` and everything again.
//! - **With no router on the bus**: nothing is read and nothing pushed; a debug line says so. It
//!   is pushed to when it comes.
//!
//! All of it in tasks of the process's runtime, so nothing here waits on the thread that draws,
//! and nothing the person sees says the router is away. No crate of the router is depended on: the batch is
//! [`super::entry`]'s, and the calls are two plain method calls.

use super::{IndexBatch, IndexEntry, ROUTER};
use futures_util::StreamExt as _;
use mail_core::Clock;
use mail_core::Store;
use mail_core::findable::{self, Changes, Findables};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zbus::Connection;
use zbus::fdo::DBusProxy;
use zbus::names::BusName;

/// Where the router serves its index.
const PATH: &str = "/org/bardo/Intents1";

/// The router's index interface.
const INTERFACE: &str = "org.bardo.Intents1.Index";

/// The error the router answers a push in another epoch with.
const MALFORMED: &str = "org.bardo.Intents1.Error.Malformed";

/// The most entries, upserts and removals together, in one push.
const BATCH: usize = 500;

/// The least time between two pushes after the first.
const EVERY: Duration = Duration::from_secs(2);

/// What wakes the pusher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nudge {
    /// The store was written to.
    Changed,
    /// The router came onto the bus.
    RouterCame,
}

/// Tells the pusher that the store was written to.
#[derive(Debug, Clone)]
struct Changed(UnboundedSender<Nudge>);

impl Changed {
    /// The store was written to. Pushed after at most [`EVERY`] (sooner after a quiet spell).
    fn said(&self) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "only fails once the pusher has gone, with nobody left to push to"
        )]
        let _ = self.0.send(Nudge::Changed);
    }
}

/// [`super::start`], where there is a session bus.
pub(super) fn start(store: Arc<Store>) {
    // The program's: this is where the loop that runs on it starts.
    let clock = Clock::system();
    crate::process::runtime().spawn(async move {
        let connection = match Connection::session().await {
            Ok(connection) => connection,
            Err(why) => {
                log::debug!("the launcher's index of mail is off: the session bus: {why}");
                return;
            }
        };
        let reading = store.clone();
        let reading_at = clock.clone();
        let read = move || {
            let (store, now) = (reading.clone(), reading_at.now());
            async move {
                read_all(&store, now)
                    .await
                    .map_err(|why| log::debug!("mail could not be read for the launcher: {why}"))
                    // Said above; that push is skipped and the next change tries again.
                    .ok()
            }
        };
        let mut written = store.subscribe();
        // Another process's commits are pushed too, for as long as this task goes on.
        let _hearing = store.hear_others().await;
        let changed = match push_on(connection, read, EVERY, clock).await {
            Ok(changed) => changed,
            Err(why) => {
                log::debug!("the launcher's index of mail is off: {why}");
                return;
            }
        };
        // Ends with the process.
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match written.recv().await {
                Ok(_) | Err(RecvError::Lagged(_)) => changed.said(),
                Err(RecvError::Closed) => return,
            }
        }
    });
}

/// Everything the launcher is told of, in one snapshot of `store`.
async fn read_all(store: &Store, now: jiff::Timestamp) -> Result<Findables, mail_core::CoreError> {
    let mut read = store.read().await?;
    findable::read(&mut read, now).await
}

/// Push what `read` reads to the router on `connection`, now and whenever [`Changed::said`] or
/// the router comes onto the bus, at most once every `every`, in tasks of the current runtime.
/// `read` is asked only while the router is there; `None` (the store could not be read) skips that
/// push. `clock` tells the time the pushes are spaced by and stamps the epochs; the wait between
/// two pushes is the runtime's timer, since the bus is a real one.
async fn push_on<R, F>(
    connection: Connection,
    read: R,
    every: Duration,
    clock: Clock,
) -> zbus::Result<Changed>
where
    R: FnMut() -> F + Send + 'static,
    F: Future<Output = Option<Findables>> + Send,
{
    let (nudge, nudges) = unbounded_channel();
    // Listened for before this returns, so a router that comes after it is heard.
    let mut came = DBusProxy::new(&connection)
        .await?
        .receive_name_owner_changed_with_args(&[(0, ROUTER)])
        .await?;
    let router = nudge.clone();
    tokio::spawn(async move {
        while let Some(change) = came.next().await {
            let here = change.args().is_ok_and(|args| args.new_owner().is_some());
            if here && router.send(Nudge::RouterCame).is_err() {
                return;
            }
        }
    });
    tokio::spawn(async move { run(&connection, read, nudges, every, &clock).await });
    Ok(Changed(nudge))
}

/// Push now, then once for each burst of nudges, for as long as anyone can nudge.
async fn run<F: Future<Output = Option<Findables>>>(
    connection: &Connection,
    mut read: impl FnMut() -> F,
    mut nudges: UnboundedReceiver<Nudge>,
    every: Duration,
    clock: &Clock,
) {
    let mut pusher = Pusher::new(connection, clock);
    pusher.push(&mut read).await;
    let mut pushed = clock.now();
    while let Some(first) = nudges.recv().await {
        // a clock set back reads as no time passed, and the whole wait is made
        let since = Duration::try_from(clock.now().duration_since(pushed)).unwrap_or_default();
        tokio::time::sleep(every.saturating_sub(since)).await;
        let mut came = first == Nudge::RouterCame;
        while let Ok(nudge) = nudges.try_recv() {
            came |= nudge == Nudge::RouterCame;
        }
        if came {
            pusher.forget();
        }
        pusher.push(&mut read).await;
        pushed = clock.now();
    }
}

/// Why a push did not go through.
enum Fault {
    /// The router has another epoch: reset, and push everything.
    Refused,
    /// The bus, or the router, failed otherwise.
    Bus(zbus::Error),
}

impl From<zbus::Error> for Fault {
    fn from(why: zbus::Error) -> Self {
        match &why {
            zbus::Error::MethodError(name, _, _) if name.as_str() == MALFORMED => Fault::Refused,
            _ => Fault::Bus(why),
        }
    }
}

/// What the router has been told, and in which epoch.
struct Pusher<'c> {
    connection: &'c Connection,
    clock: &'c Clock,
    /// The epoch the router holds what was pushed in; `None` when the next push must reset.
    epoch: Option<u64>,
    /// The last epoch started, so the next is another.
    started: u64,
    /// What the router holds.
    pushed: Findables,
}

impl<'c> Pusher<'c> {
    fn new(connection: &'c Connection, clock: &'c Clock) -> Self {
        Pusher {
            connection,
            clock,
            epoch: None,
            started: 0,
            pushed: Findables::new(),
        }
    }

    /// The next push starts over.
    fn forget(&mut self) {
        self.epoch = None;
        self.pushed.clear();
    }

    /// Whether the router is on the bus. Asked first, so a router that is not running is not
    /// started by a call, and the store is not read for nobody.
    async fn router_here(&self) -> bool {
        let (Ok(bus), Ok(router)) = (
            DBusProxy::new(self.connection).await,
            BusName::try_from(ROUTER),
        ) else {
            return false;
        };
        matches!(bus.name_has_owner(router).await, Ok(true))
    }

    /// Push what moved since the last push; everything, after a reset, when the router has
    /// another epoch or none.
    async fn push<F: Future<Output = Option<Findables>>>(&mut self, read: &mut impl FnMut() -> F) {
        if !self.router_here().await {
            log::debug!("no intent router on the bus: the launcher's index of mail waits for it");
            self.forget();
            return;
        }
        let Some(now) = read().await else {
            return;
        };
        // A refusal once is a router that restarted or forgot mail; twice in a row is not one a
        // reset mends, and waits for the next change.
        for _ in 0..2 {
            match self.send(&now).await {
                Ok(()) => {
                    self.pushed = now;
                    return;
                }
                Err(Fault::Refused) => self.forget(),
                Err(Fault::Bus(why)) => {
                    log::debug!("the launcher's index of mail was not pushed: {why}");
                    self.forget();
                    return;
                }
            }
        }
    }

    /// Send what `now` says that the router does not hold, resetting first when it must.
    async fn send(&mut self, now: &Findables) -> Result<(), Fault> {
        let epoch = match self.epoch {
            Some(epoch) => epoch,
            None => {
                let epoch = fresh(self.started, self.clock.now());
                self.started = epoch;
                self.call("Reset", &(epoch,)).await?;
                self.pushed.clear();
                self.epoch = Some(epoch);
                epoch
            }
        };
        for batch in batches(epoch, findable::changes(&self.pushed, now)) {
            let text = serde_json::to_string(&batch)
                .map_err(|why| Fault::Bus(zbus::Error::Failure(why.to_string())))?;
            self.call("Push", &(text,)).await?;
        }
        Ok(())
    }

    async fn call<B>(&self, member: &str, body: &B) -> Result<(), Fault>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType + Sync,
    {
        self.connection
            .call_method(Some(ROUTER), PATH, Some(INTERFACE), member, body)
            .await?;
        Ok(())
    }
}

/// An epoch after `last`: the time in nanoseconds, which another run of the window will not
/// have used either.
fn fresh(last: u64, now: jiff::Timestamp) -> u64 {
    let now = u64::try_from(now.as_nanosecond()).unwrap_or(0);
    now.max(last.saturating_add(1))
}

/// `changes` in `epoch`, at most [`BATCH`] entries to a push: the removals first, then the
/// upserts. Nothing to push is no batch.
fn batches(epoch: u64, changes: Changes) -> Vec<IndexBatch> {
    let empty = || IndexBatch {
        epoch,
        upserts: Vec::new(),
        removals: Vec::new(),
    };
    let mut all = Vec::new();
    let mut batch = empty();
    let mut room = |batch: &mut IndexBatch| {
        if batch.upserts.len() + batch.removals.len() == BATCH {
            all.push(std::mem::replace(batch, empty()));
        }
    };
    for (_, key) in changes.removals {
        room(&mut batch);
        batch.removals.push(key);
    }
    for found in &changes.upserts {
        room(&mut batch);
        batch.upserts.push(IndexEntry::of(found));
    }
    if !batch.upserts.is_empty() || !batch.removals.is_empty() {
        all.push(batch);
    }
    all
}

#[cfg(test)]
mod tests;
