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
pub mod junk;
pub mod key;
pub mod label;
pub mod message;
mod migrate;
pub mod outbox;
pub mod remote;
pub mod rule;
pub mod search;
pub mod sync;
pub mod thread;
mod topics;
mod transaction;
pub mod view;

use std::path::{Path, PathBuf};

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

/// The open database.
#[derive(Debug)]
pub struct Store {
    writer: SqlitePool,
    readers: SqlitePool,
    blobs: PathBuf,
    changes: broadcast::Sender<Topics>,
    generation: watch::Sender<Generation>,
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
            writer,
            readers,
            // A database path names a file, so it has a parent ("" for a bare file name: the
            // current folder).
            blobs: path.parent().unwrap_or(Path::new("")).join("blobs"),
            changes,
            generation,
        })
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
}

#[cfg(test)]
mod tests;
