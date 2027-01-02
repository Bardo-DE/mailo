//! mailo's store: one SQLite database, written by one connection and read by a few.
//!
//! A caller takes a transaction for a whole decision: [`Store::read`] for a snapshot,
//! [`Store::write`] to change rows, which also reads. The functions of the table modules take
//! one or the other. [`Write::commit`] says what changed: every subscriber gets the commit's
//! [`Topics`], and [`Store::generation`] moves on. A write that is dropped is rolled back and
//! says nothing.
//!
//! The SQL lives in `sql/` and `migrations/`, and every encoding of a value in a column is
//! `codec`'s. No sqlx type leaves the crate.

pub mod account;
pub mod blob;
pub mod blocked;
mod codec;
mod connect;
pub mod contact;
pub mod draft;
mod error;
pub mod filter;
#[cfg(test)]
mod fixture;
pub mod folder;
pub mod history;
mod in_list;
pub mod junk;
pub mod key;
mod keyset;
pub mod label;
pub mod message;
mod migrate;
pub mod not_done;
pub mod others;
pub mod outbox;
pub mod owed;
pub mod relisting;
pub mod remote;
pub mod rule;
pub mod search;
pub mod sync;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod thread;
mod topics;
mod transaction;
pub mod unjudged;
pub mod view;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::{broadcast, watch};

pub use codec::DecodeError;
pub use error::StoreError;
pub use topics::{Areas, Generation, Topics, Touched};
pub use transaction::{Read, Reads, Write};

use mail_domain::{AccountId, ThreadId};

/// How many commits a subscriber may fall behind before it is told it lagged
/// (`broadcast::error::RecvError::Lagged`), after which it should treat everything as changed.
const CHANGES_BUFFERED: usize = 256;

const CHECKPOINT_PASSIVE: &str = include_str!("../sql/store/checkpoint_passive.sql");
const CHECKPOINT_TRUNCATE: &str = include_str!("../sql/store/checkpoint_truncate.sql");

/// How much of the write-ahead log a checkpoint folds back into the database file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkpoint {
    /// What no reader and no writer is using, without waiting for any of them.
    Passive,
    /// All of it, waiting for the readers to finish, and then the log is emptied.
    Truncate,
}

/// The open database.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    writer: SqlitePool,
    readers: SqlitePool,
    blobs: PathBuf,
    changes: broadcast::Sender<Topics>,
    generation: watch::Sender<Generation>,
    /// The looking for another process's commits, while anyone holds it: one for the store,
    /// however many ask.
    others: tokio::sync::Mutex<std::sync::Weak<others::Others>>,
    /// Held by whoever is reading the words of attached files.
    reading: Arc<tokio::sync::Mutex<()>>,
}

impl Store {
    /// Opens the database at `path`, creating it if there is none, and brings its schema up to
    /// this build's. It does nothing else. The files of large blobs are kept in `blobs/` beside
    /// the database file, made when the first one is written.
    pub async fn open(path: &Path) -> Result<Store, StoreError> {
        let writer = connect::writer(path).await?;
        migrate::run(&writer).await?;
        let readers = connect::readers(path).await?;
        let (changes, _) = broadcast::channel(CHANGES_BUFFERED);
        let (generation, _) = watch::channel(Generation::default());
        Ok(Store {
            path: path.to_owned(),
            writer,
            readers,
            // A database path names a file, so it has a parent ("" for a bare file name: the
            // current folder).
            blobs: path.parent().unwrap_or(Path::new("")).join("blobs"),
            changes,
            generation,
            others: tokio::sync::Mutex::new(std::sync::Weak::new()),
            reading: Arc::default(),
        })
    }

    /// Close every connection, and wait until the database's files are let go: before a
    /// caller deletes them.
    pub async fn close(self) {
        self.readers.close().await;
        self.writer.close().await;
    }

    /// The database file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether no connection of the store is in use and no blob's file: nothing is being read or written. SQLite
    /// works on threads of its own, so a test that waits for what it asked to land waits for
    /// this, on the machine's time; a task waiting on a clock holds no connection meanwhile.
    #[cfg(any(test, feature = "testing"))]
    pub fn quiet(&self) -> bool {
        [&self.writer, &self.readers]
            .into_iter()
            .all(|pool| pool.num_idle() == pool.size() as usize)
            && !blob::working::any()
    }

    /// The turn to read the words of attached files ([`search::attachments`]), or `None` while
    /// someone else of this process has it: two readers at once would count one file's reading
    /// twice.
    pub fn attachment_turn(&self) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        // Held by another is the one way this fails.
        Arc::clone(&self.reading).try_lock_owned().ok()
    }

    /// Folds the write-ahead log back into the database file, as `how` says, on the writer's
    /// connection: it waits behind a [`Write`] that is open, and holds the writer for the one
    /// pragma only. A checkpoint that a reader kept from finishing is not an error: the
    /// log stays valid, and the next checkpoint tries again.
    pub async fn checkpoint(&self, how: Checkpoint) -> Result<(), StoreError> {
        let sql = match how {
            Checkpoint::Passive => CHECKPOINT_PASSIVE,
            Checkpoint::Truncate => CHECKPOINT_TRUNCATE,
        };
        sqlx::query(sql).execute(&self.writer).await?;
        Ok(())
    }

    /// A snapshot: everything read through it sees the database as of its first read.
    pub async fn read(&self) -> Result<Read, StoreError> {
        Ok(Read::new(self.readers.begin().await?, self.blobs.clone()))
    }

    /// The writer, inside `BEGIN IMMEDIATE`: no other write runs until this one commits or is
    /// dropped.
    pub async fn write(&self) -> Result<Write, StoreError> {
        let transaction = self.writer.begin_with("BEGIN IMMEDIATE").await?;
        Ok(Write::new(
            transaction,
            self.blobs.clone(),
            self.changes.clone(),
            self.generation.clone(),
        ))
    }

    /// What each commit from now on changed.
    pub fn subscribe(&self) -> broadcast::Receiver<Topics> {
        self.changes.subscribe()
    }

    /// The count of commits that changed something, for a reader that only needs to know that
    /// its view is stale.
    pub fn generation(&self) -> watch::Receiver<Generation> {
        self.generation.subscribe()
    }

    /// Hear another process commit to this database, for as long as any value returned is kept,
    /// on the current runtime: each such commit is told to [`Store::subscribe`] once, as
    /// [`Topics::everything`], and moves [`Store::generation`]. Asked again while one is held, the
    /// same looking is shared. A process that only writes, or ends before anyone else could
    /// write, has no need of it.
    pub async fn hear_others(&self) -> Arc<others::Others> {
        let mut held = self.others.lock().await;
        if let Some(looking) = held.upgrade() {
            return looking;
        }
        let looking = Arc::new(
            others::hear(
                &self.path,
                self.writer.clone(),
                self.changes.clone(),
                self.generation.clone(),
            )
            .await,
        );
        *held = Arc::downgrade(&looking);
        looking
    }
}

#[cfg(test)]
mod tests;
