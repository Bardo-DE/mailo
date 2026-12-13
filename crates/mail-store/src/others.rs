//! Hearing what another process commits.
//!
//! A `mailo watch` stores the mail it fetches, and `mailo` on the command line files, labels and
//! deletes: other processes, whose commits reach the database's file without passing through this
//! store's [`Write`](crate::Write), so this store cannot name what they touched. So it looks at
//! whether another connection has committed (SQLite's `data_version`, read on the writer's
//! connection, where this store's own commits do not move it) and, when one has, tells every
//! listener that anything may have changed ([`Topics::everything`]).
//!
//! # Heard, and looking
//!
//! A commit is a write to the database's file or the `-wal` beside it, and the system says when one
//! is written to, so the store looks then. The data version, not the event, decides whether
//! anything moved, so this store's own commits and a write that stored nothing tell nothing.
//!
//! The folder is watched rather than the files: SQLite removes the `-wal` when the last connection
//! closes and makes it again with the next, and a watch on the file would go with it.
//!
//! The looking goes on every [`STEADY`] for whatever the system does not say, and every [`LOOK`]
//! when the folder could not be watched. A write is heard as it reaches the file, which can be
//! before its commit is told to other connections, and the writer may be busy with a write of this
//! store's: either way the look is owed, and made again [`OWED`] later.

use std::path::Path;
use std::time::Duration;

use notify::{EventKind, RecursiveMode, Watcher as _};
use sqlx::SqlitePool;
use tokio::sync::{broadcast, mpsc, watch};

use crate::{Generation, Topics};

/// How often to look when the folder could not be watched.
const LOOK: Duration = Duration::from_secs(2);

/// How often to look while the system says when the database is written to.
///
/// Windows says a write to a file another handle holds open (SQLite's `-wal`, written to for as
/// long as the database is open) when that handle's metadata is next updated, not as the write is
/// made, so there the system's word comes late or not at all and the looking is what hears a
/// commit: it looks every second, one `PRAGMA data_version` on a connection nothing else holds.
#[cfg(not(windows))]
const STEADY: Duration = Duration::from_secs(15);
#[cfg(windows)]
const STEADY: Duration = Duration::from_secs(1);

/// How soon to look again after a look that could not tell whether a heard write committed.
const OWED: Duration = Duration::from_millis(50);

const DATA_VERSION: &str = include_str!("../sql/store/data_version.sql");

/// The looking, for as long as it is kept: dropped, it stops.
#[derive(Debug)]
pub struct Others {
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Others {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Start looking for another process's commits to the database at `path`, on the current runtime.
pub(crate) async fn hear(
    path: &Path,
    writer: SqlitePool,
    changes: broadcast::Sender<Topics>,
    generation: watch::Sender<Generation>,
) -> Others {
    // Taken before the looking is handed back, waiting for the writer if a write of this store's
    // holds it: a commit made once it is, is one it sees moved.
    let seen = baseline(&writer).await;
    let (tx, written) = mpsc::unbounded_channel();
    let watcher = on_write(path, move || {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the channel goes only with the looking, which then has nothing to be told"
        )]
        let _ = tx.send(());
    });
    let task = tokio::spawn(async move {
        // Kept for as long as the looking goes on: dropped, it stops saying.
        let watched = watcher.is_some();
        let _kept = watcher;
        look(&writer, written, watched, seen, &changes, &generation).await;
    });
    Others { task }
}

async fn look(
    writer: &SqlitePool,
    mut written: mpsc::UnboundedReceiver<()>,
    watched: bool,
    mut seen: Option<i64>,
    changes: &broadcast::Sender<Topics>,
    generation: &watch::Sender<Generation>,
) {
    let mut owed = false;
    loop {
        let every = match (owed, watched) {
            (true, _) => OWED,
            (false, true) => STEADY,
            (false, false) => LOOK,
        };
        // Real time, whatever a test's clock says: a missed notification is made up for by
        // looking at the file itself.
        let heard = match tokio::time::timeout(every, written.recv()).await {
            Ok(Some(())) => {
                // Writes heard together are one look.
                while written.try_recv().is_ok() {}
                true
            }
            Ok(None) => return,
            Err(_elapsed) => false,
        };
        let now = version(writer).await;
        // Moved only from a version known: with none to compare, the first one read is the one
        // to compare with, and says nothing.
        let moved = seen.is_some() && now.is_some() && now != seen;
        if seen.is_none() {
            seen = now;
        }
        // Having heard a write, look again soon when this look could not tell: the writer was
        // busy and answered nothing, or the write reached the file before its commit was told to
        // other connections, which the system says nothing about.
        owed = match now {
            None => owed || heard,
            Some(_) => heard && !moved,
        };
        if moved {
            seen = now;
            generation.send_modify(|Generation(count)| *count += 1);
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a send fails only when nobody subscribes, and then nobody is to be told"
            )]
            let _ = changes.send(Topics::everything());
        }
    }
}

/// The writer connection's data version to compare later looks with, waiting for the writer as
/// a write does. `None` when it cannot be read; the first look that reads one sets it then.
async fn baseline(writer: &SqlitePool) -> Option<i64> {
    let mut connection = writer
        .acquire()
        .await
        // A writer that cannot be had leaves the baseline to the first look.
        .ok()?;
    sqlx::query_scalar(DATA_VERSION)
        .fetch_one(&mut *connection)
        .await
        // As above: the first look that reads a version sets it.
        .ok()
}

/// The writer connection's data version, which another connection's commit moves and this
/// store's own do not. `None` when the writer is held by a write of this store's, which is not
/// waited for: the look is owed instead.
async fn version(writer: &SqlitePool) -> Option<i64> {
    let mut connection = writer.try_acquire()?;
    sqlx::query_scalar(DATA_VERSION)
        .fetch_one(&mut *connection)
        .await
        // A data version that cannot be read is one more look owed; the next one reads it.
        .ok()
}

/// Call `said` whenever the database at `file`, or the `-wal` beside it, is written to, for as
/// long as the watcher returned is kept; `None` when this system will not watch it.
fn on_write(file: &Path, said: impl Fn() + Send + 'static) -> Option<notify::RecommendedWatcher> {
    let name = file.file_name()?.to_owned();
    let mut wal = name.clone();
    wal.push("-wal");
    let folder = match file.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let ours = match event {
            // Reading is not committing, and this process's readers read all the time.
            Ok(event) => {
                !matches!(event.kind, EventKind::Access(_))
                    && event
                        .paths
                        .iter()
                        .any(|path| path.file_name().is_some_and(|it| it == name || it == wal))
            }
            // What could not be said (a queue that overflowed) may have been a commit.
            Err(_) => true,
        };
        if ours {
            said();
        }
    })
    .inspect_err(|error| {
        log::warn!("watching the store's file for another process's writes: {error}")
    })
    // Not watched, the looking goes on every LOOK instead; the warning says why.
    .ok()?;
    watcher
        .watch(folder, RecursiveMode::NonRecursive)
        .inspect_err(|error| {
            log::warn!("watching the store's folder for another process's writes: {error}");
        })
        // As above: looked at every LOOK instead.
        .ok()?;
    Some(watcher)
}
