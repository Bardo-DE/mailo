//! A value read from the store and kept read: what a [`Query`] answers, as a [`Live`].

use crate::client::{Changed, ClientError};
use futures_util::FutureExt as _;
use jiff::Timestamp;
use mail_store::{Generation, Read, Store};
use parking_lot::Mutex;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// A future the client's tasks drive, as a [`Job`] hands it out.
pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Something read from the store.
///
/// Its value is its key: two components asking an equal query share one value and one reading
/// of it ([`crate::client::Client::live`]). So a query holds only what it is asked with, and anything it
/// depends on that is not in the database is part of it.
pub trait Query: Clone + Eq + Send + Sync + 'static {
    /// What it answers.
    type Output: PartialEq + Send + Sync + 'static;

    /// Whether it reads anything `changed` says moved: a commit that touched nothing it reads
    /// leaves its answer as it was. A query for one conversation asks whether that
    /// conversation is among the threads touched ([`Changed::topics`]); one that counts
    /// by the clock asks for [`Changed::clock`].
    fn reads(&self, changed: &Changed) -> bool;

    /// A number equal queries share, so the client finds a value that is held without comparing
    /// the query to every other of its type. Queries that differ may share one number; `Eq`
    /// decides. The default is one number for all, which is a scan; a query that is asked in
    /// numbers, one for each conversation open, says its own ([`bucket_of`]).
    fn bucket(&self) -> u64 {
        0
    }

    /// Read it. Every read made here is of one moment of the database, which `read` is the
    /// snapshot of, and `now` is the client's clock.
    fn run(
        &self,
        read: &mut Read,
        now: Timestamp,
    ) -> impl Future<Output = Result<Self::Output, ClientError>> + Send;
}

/// A [`Query::bucket`] from what a query is made of.
pub fn bucket_of(of: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    of.hash(&mut hasher);
    hasher.finish()
}

/// A value as it stands: being read for the first time, read, or failing to be read again.
#[derive(Debug)]
pub enum Snapshot<T> {
    /// Not read yet. `last` is what an earlier query showed, for a front end to keep showing
    /// rather than flash empty; the client itself never sets it.
    Loading { last: Option<Arc<T>> },
    /// Read, and every commit up to `as_of` is in it.
    Ready { value: Arc<T>, as_of: Generation },
    /// The last reading failed. `last` is the one before that succeeded, if any did.
    Failed {
        error: ClientError,
        last: Option<Arc<T>>,
    },
}

impl<T> Clone for Snapshot<T> {
    fn clone(&self) -> Self {
        match self {
            Snapshot::Loading { last } => Snapshot::Loading { last: last.clone() },
            Snapshot::Ready { value, as_of } => Snapshot::Ready {
                value: value.clone(),
                as_of: *as_of,
            },
            Snapshot::Failed { error, last } => Snapshot::Failed {
                error: error.clone(),
                last: last.clone(),
            },
        }
    }
}

impl<T: PartialEq> PartialEq for Snapshot<T> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Snapshot::Loading { last: a }, Snapshot::Loading { last: b }) => a == b,
            (
                Snapshot::Ready {
                    value: a,
                    as_of: at,
                },
                Snapshot::Ready {
                    value: b,
                    as_of: bt,
                },
            ) => at == bt && a == b,
            (Snapshot::Failed { error: a, last: al }, Snapshot::Failed { error: b, last: bl }) => {
                a == b && al == bl
            }
            _ => false,
        }
    }
}

impl<T> Snapshot<T> {
    /// The value to show: the one read, or while loading or failing the last one there was.
    pub fn value(&self) -> Option<&Arc<T>> {
        match self {
            Snapshot::Ready { value, .. } => Some(value),
            Snapshot::Loading { last } | Snapshot::Failed { last, .. } => last.as_ref(),
        }
    }

    /// The same state, holding `last` as the value to show until there is one of its own.
    pub fn showing(self, last: Option<Arc<T>>) -> Self {
        match self {
            Snapshot::Loading { last: None } => Snapshot::Loading { last },
            Snapshot::Failed { error, last: None } => Snapshot::Failed { error, last },
            kept => kept,
        }
    }
}

/// A value the client keeps read, held. Cheap to clone; when the last clone of every `Live` for
/// a query is dropped, the client stops reading it.
pub struct Live<T> {
    source: Arc<dyn Source<T>>,
    told: tokio::sync::watch::Receiver<u64>,
    /// Moved by every reading that ends, news or not.
    read: tokio::sync::watch::Receiver<u64>,
}

impl<T> Clone for Live<T> {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            told: self.told.clone(),
            read: self.read.clone(),
        }
    }
}

impl<T> std::fmt::Debug for Live<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Live")
    }
}

impl<T: Send + Sync + 'static> Live<T> {
    /// The value as it stands. Never reads the store and never waits on a reading: a lock held
    /// for as long as it takes to clone an `Arc`.
    pub fn snapshot(&self) -> Snapshot<T> {
        self.source.snapshot()
    }

    /// Resolves once the value has changed since this `Live` last saw it, with `false` when the
    /// client has stopped and it never will again. A new answer equal to the last one is not a
    /// change.
    pub async fn changed(&mut self) -> bool {
        self.told.changed().await.is_ok()
    }

    /// Resolves once a reading has ended since this `Live` last saw one, whether or not it came
    /// to a different answer: for a front end that waits for its own write to be in the value
    /// (`Snapshot::Ready::as_of`), which an answer equal to the last one, read after the write,
    /// would otherwise never tell it. `false` when the client has stopped and none ever will.
    pub async fn read_again(&mut self) -> bool {
        self.read.changed().await.is_ok()
    }

    /// Wait up to `timeout` for the value to be read, here on this thread: for a caller that must
    /// have it before it goes on, such as a window's first frame. `None` when it was not read in
    /// time or its reading failed; the caller then goes on with what the `Live` shows as it
    /// stands. Never reads the store itself: the client's tasks do.
    ///
    /// Real time, whatever the client's clock says: it waits for real threads to finish reading.
    pub fn wait_for(&self, timeout: std::time::Duration) -> Option<Arc<T>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match self.snapshot() {
                Snapshot::Ready { value, .. } => return Some(value),
                Snapshot::Failed { .. } => return None,
                Snapshot::Loading { .. } => {}
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// Wait for the value to be read, here on this thread. For tests.
    #[cfg(feature = "testing")]
    pub fn wait(&self) -> Arc<T> {
        match self.wait_for(std::time::Duration::from_secs(10)) {
            Some(value) => value,
            None => match self.snapshot() {
                Snapshot::Failed { error, .. } => panic!("the value could not be read: {error}"),
                _ => panic!("the value was not read within ten seconds"),
            },
        }
    }
}

/// What a [`Live`] reads its value from: an [`Entry`], seen without its query's type.
trait Source<T>: Send + Sync {
    fn snapshot(&self) -> Snapshot<T>;
}

/// An entry seen as work: what the client's tasks hold.
pub(crate) trait Job: Send + Sync {
    /// Whether it reads anything `changed` says moved.
    fn reads(&self, changed: &Changed) -> bool;
    /// The store changed under it. Whether it should be put in the queue: not when it already
    /// is, and not while it is being read, when it is read again as that reading ends.
    fn stale(&self) -> bool;
    /// Read it, and keep the answer. Whether it went stale while being read and wants the queue
    /// again.
    fn run<'a>(&'a self, store: &'a Store, now: Timestamp) -> BoxFuture<'a, bool>;
}

/// One query's value, shared by every [`Live`] for it.
pub(crate) struct Entry<Q: Query> {
    query: Q,
    state: Mutex<State<Q::Output>>,
    tell: tokio::sync::watch::Sender<u64>,
    /// Moved each time a reading ends, whether it was news or not.
    read: tokio::sync::watch::Sender<u64>,
}

struct State<T> {
    snapshot: Snapshot<T>,
    /// In the queue, not yet taken.
    queued: bool,
    /// Being read now.
    running: bool,
    /// Went stale while being read: read again as soon as this reading ends.
    again: bool,
}

impl<Q: Query> Entry<Q> {
    /// A value not read yet, and marked as queued: whoever makes one queues it, or reads it.
    pub(crate) fn new(query: Q) -> Arc<Self> {
        Arc::new(Self {
            query,
            state: Mutex::new(State {
                snapshot: Snapshot::Loading { last: None },
                queued: true,
                running: false,
                again: false,
            }),
            tell: tokio::sync::watch::Sender::new(0),
            read: tokio::sync::watch::Sender::new(0),
        })
    }

    /// A [`Live`] of this entry, which keeps it alive.
    pub(crate) fn live(self: &Arc<Self>) -> Live<Q::Output> {
        Live {
            told: self.tell.subscribe(),
            read: self.read.subscribe(),
            source: self.clone(),
        }
    }
}

impl<Q: Query> Source<Q::Output> for Entry<Q> {
    fn snapshot(&self) -> Snapshot<Q::Output> {
        self.state.lock().snapshot.clone()
    }
}

impl<Q: Query> Entry<Q> {
    /// One reading: a snapshot of the store, and the query run over it.
    async fn read(&self, store: &Store, now: Timestamp) -> Result<Q::Output, ClientError> {
        let mut read = store.read().await?;
        self.query.run(&mut read, now).await
    }

    async fn run_once(&self, store: &Store, now: Timestamp) -> bool {
        {
            let mut state = self.state.lock();
            state.queued = false;
            state.running = true;
        }
        // Before the reading begins, so every commit up to it is one the reading sees.
        let as_of = *store.generation().borrow();
        // A reading that panics is a failed reading, not a reader gone: `running` is cleared
        // below either way, so the entry reads again at the next commit.
        let answer = std::panic::AssertUnwindSafe(self.read(store, now))
            .catch_unwind()
            .await
            .unwrap_or_else(|panicked| Err(ClientError::Panicked(panic_text(panicked.as_ref()))));
        let mut state = self.state.lock();
        state.running = false;
        let last = state.snapshot.value().cloned();
        let (next, news) = match answer {
            // The same answer again is not news, but it is newer: a front end waiting for its
            // write to be in the value reads `as_of`.
            Ok(value) => match last {
                Some(last) if *last == value => (
                    Snapshot::Ready { value: last, as_of },
                    matches!(state.snapshot, Snapshot::Failed { .. }),
                ),
                _ => (
                    Snapshot::Ready {
                        value: Arc::new(value),
                        as_of,
                    },
                    true,
                ),
            },
            Err(error) => {
                log::warn!("a value could not be read: {error}");
                (Snapshot::Failed { error, last }, true)
            }
        };
        state.snapshot = next;
        let again = std::mem::take(&mut state.again);
        if again {
            state.queued = true;
        }
        drop(state);
        if news {
            self.tell.send_modify(|told| *told += 1);
        }
        self.read.send_modify(|read| *read += 1);
        again
    }
}

/// What a panic said, for the log and for the [`ClientError`] a reading that panicked comes to.
pub(crate) fn panic_text(panicked: &(dyn std::any::Any + Send)) -> String {
    panicked
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| panicked.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a reading panicked".to_owned())
}

impl<Q: Query> Job for Entry<Q> {
    fn reads(&self, changed: &Changed) -> bool {
        self.query.reads(changed)
    }

    fn stale(&self) -> bool {
        let mut state = self.state.lock();
        if state.running {
            state.again = true;
            return false;
        }
        if state.queued {
            return false;
        }
        state.queued = true;
        true
    }

    fn run<'a>(&'a self, store: &'a Store, now: Timestamp) -> BoxFuture<'a, bool> {
        Box::pin(self.run_once(store, now))
    }
}
