//! The one way a connection is made: WAL, a busy timeout, foreign keys enforced, and on the
//! writer a limit to the log it leaves.

use std::path::Path;
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

use crate::StoreError;

/// How long a statement waits on a lock before it fails with [`StoreError::Busy`].
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// How large the write-ahead log is left on disk once a checkpoint has folded it back: SQLite
/// truncates it to this when the next write restarts it, so a log a long run grew does not stay
/// as large as it got.
const LOG_LEFT: &str = "67108864";

/// How many snapshots may be open at once.
const READERS: u32 = 4;

fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .journal_mode(SqliteJournalMode::Wal)
        // In WAL mode a commit is durable once the WAL is synced at a checkpoint; a crash can
        // lose the last commits but never corrupt the file.
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(BUSY_TIMEOUT)
        .foreign_keys(true)
}

/// The one connection that writes, creating the file if there is none.
pub(crate) async fn writer(path: &Path) -> Result<SqlitePool, StoreError> {
    let pool = SqlitePoolOptions::new()
        .min_connections(1)
        .max_connections(1)
        // A connection to a file does not drop as a network one does: there is nothing to test,
        // and nothing gained by closing one that sits idle or has lived long, only a reopening.
        .test_before_acquire(false)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(
            options(path)
                .create_if_missing(true)
                .pragma("journal_size_limit", LOG_LEFT),
        )
        .await?;
    Ok(pool)
}

/// The connections that read. They cannot write, whatever SQL they are handed. All are opened
/// here, so a read never waits for one to be made and a file that cannot be read fails the open.
pub(crate) async fn readers(path: &Path) -> Result<SqlitePool, StoreError> {
    let pool = SqlitePoolOptions::new()
        .min_connections(READERS)
        .max_connections(READERS)
        // As the writer's.
        .test_before_acquire(false)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(options(path).read_only(true))
        .await?;
    Ok(pool)
}
