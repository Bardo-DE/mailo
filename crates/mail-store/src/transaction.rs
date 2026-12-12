//! The two kinds of transaction a caller holds.

use std::path::{Path, PathBuf};

use sqlx::{Sqlite, SqliteConnection, Transaction};
use tokio::sync::{broadcast, watch};

use crate::{AccountId, Areas, Generation, StoreError, ThreadId, Topics};

pub(crate) mod sealed {
    use sqlx::SqliteConnection;

    /// The connection under a transaction. The trait cannot be named outside the crate, so
    /// neither can its method: no sqlx type leaves the store.
    pub trait Sealed {
        fn connection(&mut self) -> &mut SqliteConnection;
        /// The folder the files of large blobs are in.
        fn blobs(&self) -> &std::path::Path;
    }
}

/// A transaction that can be read from: a [`Read`], or a [`Write`], which sees its own writes.
pub trait Reads: sealed::Sealed + Send {}

/// A snapshot, on one of the read-only connections. Dropping it ends it.
#[derive(Debug)]
pub struct Read {
    transaction: Transaction<'static, Sqlite>,
    blobs: PathBuf,
}

impl Read {
    pub(crate) fn new(transaction: Transaction<'static, Sqlite>, blobs: PathBuf) -> Read {
        Read { transaction, blobs }
    }
}

impl sealed::Sealed for Read {
    fn connection(&mut self) -> &mut SqliteConnection {
        &mut self.transaction
    }

    fn blobs(&self) -> &Path {
        &self.blobs
    }
}

impl Reads for Read {}

/// A write on the one writing connection. [`Write::commit`] keeps it; dropping it rolls it back.
#[derive(Debug)]
pub struct Write {
    transaction: Transaction<'static, Sqlite>,
    topics: Topics,
    blobs: PathBuf,
    changes: broadcast::Sender<Topics>,
    generation: watch::Sender<Generation>,
}

impl Write {
    pub(crate) fn new(
        transaction: Transaction<'static, Sqlite>,
        blobs: PathBuf,
        changes: broadcast::Sender<Topics>,
        generation: watch::Sender<Generation>,
    ) -> Write {
        Write {
            transaction,
            topics: Topics::default(),
            blobs,
            changes,
            generation,
        }
    }

    /// Commits, then says what changed: the [`Topics`] go to every subscriber and the generation
    /// moves on. A commit that changed nothing says nothing. The topics are returned too.
    pub async fn commit(self) -> Result<Topics, StoreError> {
        let Write {
            transaction,
            topics,
            blobs: _,
            changes,
            generation,
        } = self;
        transaction.commit().await?;
        if !topics.is_empty() {
            generation.send_modify(|Generation(count)| *count += 1);
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a send fails only when nobody subscribes, and then nobody is to be told"
            )]
            let _ = changes.send(topics.clone());
        }
        Ok(topics)
    }

    pub(crate) fn touch_thread(&mut self, thread: ThreadId) {
        self.topics.threads.add(thread);
    }

    pub(crate) fn touch_every_thread(&mut self) {
        self.topics.threads.add_all();
    }

    pub(crate) fn touch_account(&mut self, account: AccountId) {
        self.topics.accounts.add(account);
    }

    pub(crate) fn touch(&mut self, areas: Areas) {
        self.topics.areas |= areas;
    }
}

impl sealed::Sealed for Write {
    fn connection(&mut self) -> &mut SqliteConnection {
        &mut self.transaction
    }

    fn blobs(&self) -> &Path {
        &self.blobs
    }
}

impl Reads for Write {}
