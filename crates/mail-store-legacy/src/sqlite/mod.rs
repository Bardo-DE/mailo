//! The real [`Store`]: SQLite in WAL mode, with FTS5.

mod account_prefs;
mod accounts;
mod binned;
mod commit;
mod contacts;
mod copies;
mod destroyed;
mod draft;
mod folders;
mod forget;
mod sweep;
pub use forget::Freed;
pub use sweep::BlobsSwept;
mod cards;
mod found;
mod graph_push;
mod groups;
mod invite;
mod junk;
mod keywords;
mod offline;
mod opened;
pub(crate) mod outbox;
mod passes;
mod pgp;
mod placed;
mod read;
mod receipt;
mod reflow;
pub use reflow::Kept;
mod reparse;
mod row;
mod rules;
mod search;
mod signatures;
mod singles;
pub use singles::MessageRow;
mod smime;
mod template;
mod views;
mod vips;
mod write;
#[cfg(feature = "testing")]
pub(crate) use write::INGEST_CHUNK;

use crate::blob::BlobStore;
use crate::changes::{Changes, Committed, Generation, Topics};
use crate::{StoreError, migrate};
use parking_lot::{ReentrantMutex, ReentrantMutexGuard};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

/// A connection to the on-disk database, plus the blob store beside it.
///
/// One connection, not a pool. Every method takes `&self` and SQLite serializes writes anyway;
/// a pool would buy parallel reads at the cost of having to reason about a writer and a reader
/// disagreeing about what a thread's summary says. Revisit when a profile says to.
///
/// **The profile, since it now exists** (`tests/store/concurrency.rs`): a reader looping on the list
/// query alongside a sync writing nine 200-message batches completed 23 reads — roughly ten
/// repaints a second while mail is absorbing. Reads and writes take turns for the length of a
/// batch, which is visible as a list that updates in steps during a sync rather than smoothly.
///
/// Read-only connections beside it change that answer, and the worry above is the right one
/// to have: a second connection reading a half-written thread summary *is* a wrong answer, so
/// the readers are never used inside a write. What keeps that true is a signature rather than
/// a rule — `summary_of`, `messages_of`, `labels_of` and `read_message` take the connection
/// they should read from, so a write path physically cannot hand them a reader. Every other read
/// asks [`SqliteStore::reader`], which hands a thread that already holds the writer the writer
/// again, so a read inside a write is a read of that write.
///
/// The second half is that a write does not hold the writer for long: an ingest commits every
/// `INGEST_CHUNK` entries rather than once per batch, so a write that has to wait waits for one
/// chunk and not a mailbox.
#[derive(Debug)]
pub struct SqliteStore {
    /// Behind a mutex because `rusqlite::Connection` is `Send` but **not `Sync`**, so an
    /// `Arc<SqliteStore>` shared between the UI thread and a sync task would not compile
    /// without it. SQLite serialises writes regardless, and WAL's concurrent readers are
    /// concurrent across *connections*, so one guarded connection is honest about what is
    /// actually happening rather than pretending at parallelism a single handle cannot give.
    ///
    /// **Reentrant**, and that is not an optimisation. `write_patch` takes the connection to
    /// open a transaction and then calls `write_change`, which needs it again; with a plain
    /// `std::sync::Mutex` that is a deadlock — the process simply stops, with no error and no
    /// panic. A reentrant lock is sound here because `rusqlite` only ever needs `&Connection`,
    /// so recursion hands out a second shared reference rather than aliasing a mutable one.
    db: ReentrantMutex<Connection>,
    /// Connections that only ever read.
    ///
    /// WAL gives concurrent readers, but concurrent *across connections*: with one handle every
    /// query in this process waits behind whatever is committing, and the comment above the
    /// pragmas claimed a benefit this struct could not deliver. These are what make it true.
    ///
    /// Empty for an in-memory database, which is not a file two connections can share — a second
    /// `:memory:` handle opens a second, empty database. Tests fall back to the writer, which is
    /// what they already had.
    ///
    /// A bounded `Vec` rather than one per thread, so a process that spawns tasks freely cannot
    /// open file handles without limit; `try_lock` in turn takes the first free one.
    readers: Vec<ReentrantMutex<Connection>>,
    blobs: BlobStore,
    /// Who hears a commit, and what the writer has done under its current hold
    /// ([`crate::changes`]).
    changes: Changes,
    /// The database's file, for [`SqliteStore::file`]. `None` for an in-memory database.
    file: Option<PathBuf>,
    /// Outbox rows a draft's newer upload took the place of, which an attempt already under way
    /// may still settle ([`SqliteStore::settle`]). Only those; any other row that is gone is a
    /// mistake of the caller's.
    replaced: std::sync::Mutex<std::collections::BTreeSet<i64>>,
    /// The directory a test store's blobs live in, removed with the store.
    #[cfg(feature = "testing")]
    pub(crate) scratch: Option<tempfile::TempDir>,
    /// What a test runs after each chunk of an ingest commits; see `testing::on_ingest_chunk`.
    #[cfg(feature = "testing")]
    pub(crate) on_chunk: parking_lot::Mutex<Option<crate::testing::ChunkHook>>,
}

/// Make the database at `path` its owner's alone (0600), before SQLite opens it: created so if it
/// is new, narrowed if an earlier version made it under the umask, and its `-wal` and `-shm` with
/// it. SQLite gives the `-wal` and `-shm` it makes the database file's own mode, so once the
/// database is 0600 they are too.
fn private_files(path: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(StoreError::db)?;
        for suffix in ["", "-wal", "-shm"] {
            let mut file = path.as_os_str().to_owned();
            file.push(suffix);
            let file = std::path::PathBuf::from(file);
            match std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(StoreError::db(e));
                }
                _ => {}
            }
        }
    }
    #[cfg(not(unix))]
    // Nothing to narrow where there are no unix modes: the path is not an error to discard.
    let _ = path;
    Ok(())
}

/// How much of the write-ahead log a checkpoint is to fold back, and how hard to try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkpoint {
    /// As much as no reader or writer is in the way of, without waiting for anyone. Cheap enough
    /// to run after every sync pass.
    Passive,
    /// All of it, waiting out readers if need be, and then the file is cut to nothing. For when
    /// the process is ending or the file is already large.
    Truncate,
}

/// How many read-only connections to open beside the writer.
///
/// Three: the window's list, whatever the reader is showing, and a sync pass asking what it
/// already holds. More would be file handles against a mailbox that belongs to one person.
const READERS: usize = 3;

thread_local! {
    /// Whether the last reader is kept for this thread ([`SqliteStore::reserve_reader_for_this_thread`]).
    static RESERVED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How many prepared statements each connection keeps.
///
/// One ingest runs some thirty distinct statements per message and per thread, and `rusqlite`
/// keeps sixteen by default; past that the least recent is finalized and the next message parses
/// it again, so the cache would cost a lookup and save nothing.
const STATEMENT_CACHE: usize = 64;

impl SqliteStore {
    /// Open or create the database at `db_path`, with blobs under `blob_root`.
    pub fn open(
        db_path: impl AsRef<Path>,
        blob_root: impl AsRef<Path>,
    ) -> Result<Self, StoreError> {
        let path = db_path.as_ref().to_path_buf();
        private_files(&path)?;
        let db = Connection::open(&path).map_err(StoreError::db)?;
        let mut store = Self::from_connection(db, blob_root)?;
        store.file = Some(path.clone());
        // After `from_connection`, which is what runs the migrations: a reader opened against an
        // unmigrated file would be a connection whose schema does not exist yet.
        for _ in 0..READERS {
            let reader = Connection::open(&path).map_err(StoreError::db)?;
            reader
                .execute_batch(
                    "PRAGMA journal_mode = WAL;
                     PRAGMA busy_timeout = 5000;",
                )
                .map_err(StoreError::db)?;
            reader.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
            // Before `query_only`: a TEMP vocab table is per connection, and a query-only
            // connection is not allowed to create one.
            search::ensure_vocab(&reader)?;
            reader
                .execute_batch("PRAGMA query_only = ON;")
                .map_err(StoreError::db)?;
            store.readers.push(ReentrantMutex::new(reader));
        }
        Ok(store)
    }

    /// An in-memory database. Tests only: it vanishes when dropped.
    pub fn in_memory(blob_root: impl AsRef<Path>) -> Result<Self, StoreError> {
        let db = Connection::open_in_memory().map_err(StoreError::db)?;
        Self::from_connection(db, blob_root)
    }

    fn from_connection(
        mut db: Connection,
        blob_root: impl AsRef<Path>,
    ) -> Result<Self, StoreError> {
        // WAL lets a reader run while a writer commits, which is what keeps the UI responsive
        // during a sync — and that is true across *connections*, which is why read-only ones
        // are opened beside this handle. NORMAL trades a fsync per commit for the small risk of
        // losing the last transaction on power loss — acceptable, because the server still has
        // the mail.
        //
        // `busy_timeout` is what happens when two *writers* meet, which WAL does not help with:
        // SQLite serialises them, and the second either waits or is told "database is locked".
        // Two writers is not an edge case here — `mailo sync` in a terminal while the window is
        // open is an ordinary thing to do, and so is a scheduled sync overlapping a manual one.
        //
        // Five seconds against transactions that are one fetch batch long, which the scale
        // tests measure in milliseconds. Written down rather than inherited: `rusqlite` happens
        // to default to the same five seconds, and a default that nothing names is a behaviour
        // nobody notices changing.
        //
        // `journal_size_limit` is what lets the `-wal` file shrink: without it SQLite keeps the
        // file at its largest size forever, since it only ever rewinds to the start and reuses
        // the space. One big sync would leave hundreds of megabytes on disk for good. With it, a
        // checkpoint that has folded the whole log back in truncates what is past the limit.
        // Sixty-four megabytes is room for any ordinary pass to run without growing the file.
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA journal_size_limit = 67108864;",
        )
        .map_err(StoreError::db)?;
        db.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
        migrate::migrate(&db)?;
        backfill_fts(&db)?;
        search::ensure_vocab(&db)?;
        // After the migrations, which no one is listening to yet. SQLite calls the hook only for
        // a transaction that wrote, and calls it before the commit is made: what it marks is
        // said when the writer is let go of, by which time the commit is there for readers.
        //
        // No `update_hook`, which would say which tables: SQLite does not call it for a
        // WITHOUT ROWID table (`folders`, `message_labels`, `sync_state`, `pending_changes`), so
        // the write methods say what they touch instead. Nor a `rollback_hook`: a transaction
        // rolled back never reached the commit hook, so it already says nothing, and a commit
        // that fails after the hook let it through is told as one, which costs a recount and
        // never a stale window.
        let changes = Changes::default();
        let committed = changes.commit_flag();
        db.commit_hook(Some(move || {
            committed.store(true, Ordering::Relaxed);
            // `false` lets the commit go ahead.
            false
        }))
        .map_err(StoreError::db)?;
        let store = Self {
            db: ReentrantMutex::new(db),
            readers: Vec::new(),
            blobs: BlobStore::new(blob_root.as_ref().to_path_buf()),
            changes,
            file: None,
            replaced: std::sync::Mutex::new(std::collections::BTreeSet::new()),
            #[cfg(feature = "testing")]
            scratch: None,
            #[cfg(feature = "testing")]
            on_chunk: parking_lot::Mutex::new(None),
        };
        store.refresh_queued_summaries()?;
        store.backfill_contacts()?;
        Ok(store)
    }

    /// Re-derive every summary a migration queued, forgetting each one as it is rebuilt.
    ///
    /// For a derivation change SQL cannot express; see `0007_resummarize.sql`. Nothing queued is
    /// one indexed count and no work.
    fn refresh_queued_summaries(&self) -> Result<(), StoreError> {
        let queued: Vec<String> = {
            let db = self.connection();
            let mut stmt = db.prepare("SELECT thread FROM summaries_to_refresh")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };
        if queued.is_empty() {
            return Ok(());
        }
        // Held for the whole pass: the lock is reentrant, so `refresh_summary` takes it again
        // inside this transaction rather than waiting on it.
        let db = self.connection();
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)
            .map_err(StoreError::db)?;
        for thread in queued {
            let id: uuid::Uuid = thread
                .parse()
                .map_err(|e: uuid::Error| StoreError::Decode {
                    what: "summaries_to_refresh.thread".to_owned(),
                    why: e.to_string(),
                })?;
            // One thread that no longer decodes keeps the summary it had, and stays queued for
            // the next open. Failing here would stop the database opening at all, over one row,
            // on the first run after an upgrade; saying nothing would leave it stale for ever.
            match self.refresh_summary(mail_domain::ThreadId::from_uuid(id)) {
                Ok(()) => {
                    tx.execute(
                        "DELETE FROM summaries_to_refresh WHERE thread = ?1",
                        [&thread],
                    )?;
                }
                Err(e) => log::warn!("the summary of thread {thread} was not rebuilt: {e}"),
            }
        }
        tx.commit().map_err(StoreError::db)?;
        Ok(())
    }
}

/// Mark the remote part `section` of `attachments` as held in `blob`. Shared by both stores so
/// "which attachment is that section" has one answer.
pub(crate) fn held(
    attachments: &mut [mail_domain::Attachment],
    message: MessageId,
    section: &mail_domain::Section,
    blob: mail_domain::BlobId,
    size: u64,
) -> Result<(), StoreError> {
    let part = attachments
        .iter_mut()
        .find(|a| matches!(&a.content, mail_domain::PartContent::Remote { section: s } if s == section))
        .ok_or_else(|| StoreError::NoPart {
            message,
            section: section.clone(),
        })?;
    part.content = mail_domain::PartContent::Held(blob);
    part.size = size;
    Ok(())
}

/// Fill `messages.fts_text` for rows that predate migration 0004, or that a later one cleared.
///
/// The migration could not: segmenting a run of ideographs into bigrams is not something SQL can
/// express, and the whole point of that migration is that the indexed text is no longer the
/// message columns. So it runs here, once, over the rows that have no segmented text yet — and
/// the `AFTER UPDATE` trigger reindexes each one as it is written.
///
/// [`BACKFILL_BATCH`] rows at a time, each batch in a transaction of its own: a migration that
/// clears every row's text leaves the whole mailbox to index, and one transaction over all of it
/// holds the writer, and the memory of every row, for as long as it takes. A batch that fails
/// leaves the earlier ones done, and the next open goes on from there.
///
/// Cheap to check and cheap to skip: a database that has already been backfilled finds no row
/// without text and does no work at all.
fn backfill_fts(db: &Connection) -> Result<(), StoreError> {
    /// One row's worth of the columns the index is built from.
    type Indexed = (
        i64,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
        String,
    );
    loop {
        let rows: Vec<Indexed> = {
            let mut stmt = db
                .prepare(
                    "SELECT rowid, subject, from_name, from_email, recipients, body_text, attachments
                     FROM messages WHERE fts_text IS NULL LIMIT ?1",
                )
                .map_err(StoreError::db)?;
            let mapped = stmt
                .query_map([BACKFILL_BATCH], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                })
                .map_err(StoreError::db)?;
            mapped
                .collect::<Result<Vec<_>, _>>()
                .map_err(StoreError::db)?
        };
        if rows.is_empty() {
            return Ok(());
        }
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)
            .map_err(StoreError::db)?;
        for (rowid, subject, from_name, from_email, recipients, body_text, attachments) in rows {
            // A row whose recipients no longer decode is indexed without them, rather than
            // stopping the database from opening over one message.
            let recipients: read::Recipients =
                // recipients that no longer decode are indexed as none (see above)
                row::json("Message.recipients", &recipients).unwrap_or_default();
            let attachments: Vec<mail_domain::Attachment> =
                // Its attachments likewise: indexed without their names rather than not at all.
                row::json("Message.attachments", &attachments).unwrap_or_default();
            // A sender no longer an address is left out of the index with its message.
            let Ok(from) = row::sender("Message.from", from_name, &from_email) else {
                continue;
            };
            let text = crate::sql::message_index(
                &subject,
                from.as_ref(),
                &recipients.to,
                &recipients.cc,
                body_text.as_deref(),
                &attachments,
            );
            tx.execute(
                "UPDATE messages SET fts_text = ?2 WHERE rowid = ?1",
                rusqlite::params![rowid, text],
            )
            .map_err(StoreError::db)?;
        }
        tx.commit().map_err(StoreError::db)?;
    }
}

/// How many rows [`backfill_fts`] indexes in one transaction.
const BACKFILL_BATCH: i64 = 1000;

impl SqliteStore {
    /// The blobs, for callers that need to read a raw message or an attachment.
    pub fn blobs(&self) -> crate::blob::Blobs<'_> {
        crate::blob::Blobs::of(self)
    }

    /// The files and rows blobs are kept in, for the store's own code to read through a
    /// connection it chose.
    pub(crate) fn files(&self) -> &BlobStore {
        &self.blobs
    }

    /// The underlying connection, the one that writes.
    ///
    /// Reentrant: taking it twice on one thread is normal here, because a public method opens a
    /// transaction and then calls helpers that each need the connection again. With a plain
    /// mutex that is a deadlock, and a deadlock has no error message.
    ///
    /// What is committed under it is said when the outermost hold is let go of; a write that
    /// knows what it touches takes the writer through [`Self::touch`] instead, so it is said as
    /// that rather than as everything.
    pub(crate) fn connection(&self) -> Writer<'_> {
        let held = self.db.lock();
        self.changes.enter(held.total_changes());
        Writer {
            held,
            changes: &self.changes,
        }
    }

    /// The writer, for a write that touches `topics`: what a commit under this hold (or the
    /// outermost one it is inside) is said to have changed.
    pub(crate) fn touch(&self, topics: Topics) -> Writer<'_> {
        let writer = self.connection();
        self.changes.declare(topics);
        writer
    }

    /// Hear every commit this store makes from now on, as it is made: one [`Committed`] for
    /// each time the writer is let go of with something committed under it.
    ///
    /// Not another process's commits, which go to the file without passing through here: those
    /// are heard by watching the file and [`Self::data_version`].
    pub fn subscribe(&self) -> std::sync::mpsc::Receiver<Committed> {
        self.changes.subscribe(None)
    }

    /// [`Self::subscribe`], with `wake` called on the committing thread each time a commit is
    /// waiting: for a subscriber with no thread of its own blocked on the receiver.
    pub fn subscribe_waking(
        &self,
        wake: crate::changes::Wake,
    ) -> std::sync::mpsc::Receiver<Committed> {
        self.changes.subscribe(Some(wake))
    }

    /// Keep the last reader for the calling thread, the one whose reads must never queue behind
    /// another thread's: every other thread — the client's read workers holding a snapshot, a
    /// sync pass reading what it already holds — reads on the others, however long it holds one.
    /// Several threads may say so; they share the last reader among themselves alone.
    pub fn reserve_reader_for_this_thread() {
        RESERVED.set(true);
    }

    /// How many connections read beside the writer: none for an in-memory database. What a
    /// caller that reads on threads of its own sizes them by, leaving one free.
    pub fn reader_count(&self) -> usize {
        self.readers.len()
    }

    /// The generation of the last commit this store has said it made. Read before a read
    /// begins, it is a commit that read is sure to see.
    pub fn generation(&self) -> Generation {
        self.changes.generation()
    }

    /// Run `read` with every read on this thread seeing one moment of the database.
    ///
    /// Each read normally takes whichever reader is free and sees the database as it is then,
    /// so twenty counts made one after another can straddle a commit, and a badge can count a
    /// message its list does not have yet. Here one reader is held for the thread in one read
    /// transaction, and [`Self::reader`] hands the thread that reader every time, so everything
    /// `read` asks is answered from the same snapshot, whatever commits meanwhile.
    ///
    /// Nested, or inside a write, `read` simply runs: the snapshot or the write already held is
    /// the one it sees. An in-memory database has no readers, and holds the writer instead.
    pub fn read_pinned<T>(&self, read: impl FnOnce() -> T) -> Result<T, StoreError> {
        let held_already = self.db.is_owned_by_current_thread()
            || self
                .readers
                .iter()
                .any(ReentrantMutex::is_owned_by_current_thread);
        if held_already {
            return Ok(read());
        }
        if self.readers.is_empty() {
            let _writer = self.db.lock();
            return Ok(read());
        }
        let pinned = Pinned::begin(self.reader())?;
        let answer = read();
        drop(pinned);
        Ok(answer)
    }

    /// The file the database is in, when it is in one: what another process's commit writes to
    /// (with the `-wal` beside it), so what a window watches to learn of one. `None` in memory.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// How many bytes the `-wal` file beside the database holds on disk: zero in memory, or when
    /// there is none.
    pub fn log_size(&self) -> u64 {
        let Some(file) = &self.file else { return 0 };
        let mut log = file.as_os_str().to_owned();
        log.push("-wal");
        std::fs::metadata(log).map_or(0, |meta| meta.len())
    }

    /// Fold the write-ahead log back into the database file, as `how` says.
    ///
    /// The writer is held for this one pragma and no longer. A failure is returned. A
    /// checkpoint a reader kept from finishing is logged and is not one: the log stays valid, and
    /// the next checkpoint tries again.
    pub fn checkpoint(&self, how: Checkpoint) -> Result<(), StoreError> {
        let sql = match how {
            Checkpoint::Passive => "PRAGMA wal_checkpoint(PASSIVE)",
            Checkpoint::Truncate => "PRAGMA wal_checkpoint(TRUNCATE)",
        };
        let (busy, log, checkpointed) = self
            .connection()
            .query_row(sql, [], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(StoreError::db)?;
        if busy != 0 {
            log::warn!(
                "a {how:?} checkpoint was held up by a reader: {checkpointed} of {log} pages folded back"
            );
        } else {
            log::debug!("a {how:?} checkpoint folded {checkpointed} of {log} pages back");
        }
        Ok(())
    }

    /// A number that differs from the last one it returned once another connection has
    /// committed: another process's, such as `mailo watch` beside the window. Commits through
    /// this store's own connection do not change it.
    ///
    /// SQLite's `PRAGMA data_version`, which counts per connection, so it is always asked of the
    /// writer, the one connection every write of this store goes through. `None` when that
    /// connection is busy on another thread: asked again, it answers, and nothing waits here.
    pub fn data_version(&self) -> Option<i64> {
        self.db
            .try_lock()?
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            // a busy writer, or an unreadable pragma, has no version this time: asked again, it answers
            .ok()
    }

    /// A connection for reading, which is not the one that writes.
    ///
    /// The first free reader, or the writer when there are none — an in-memory database has
    /// none, because a second `:memory:` handle is a second, empty database rather than a second
    /// view of this one.
    ///
    /// **Never inside a write.** A reader is a different connection, so it sees the last
    /// committed state and not the transaction in progress; a helper reading through this while
    /// `write_patch` had a transaction open would answer with the world as it was before the
    /// change it is part of. That is why `summary_of`, `messages_of`, `labels_of` and
    /// `read_message` take a `&Connection` instead of reaching for one: the caller says which
    /// world it means, and the compiler will not let a write path forget.
    ///
    /// Every other read can come here without that care, because this is what keeps the rule:
    /// a thread already holding the writer is handed the writer again. Every write holds it for
    /// as long as its transaction is open (the transaction borrows the guard), so a read made
    /// anywhere inside one — `write_folders` asking what folder work is queued, an ingest asking
    /// which message a key names — reads the transaction it is part of, and takes nothing it
    /// could wait on. Only a thread that holds no part of the writer reads beside it.
    ///
    /// A thread inside [`Self::read_pinned`] is handed its pinned reader again, so every read it
    /// makes is of the one snapshot.
    ///
    /// The last reader is kept for the threads it is reserved for
    /// ([`Self::reserve_reader_for_this_thread`]), so their reads never wait behind another
    /// thread's, pinned or slow.
    pub(crate) fn reader(&self) -> ReentrantMutexGuard<'_, Connection> {
        if self.db.is_owned_by_current_thread() {
            return self.db.lock();
        }
        if let Some(pinned) = self
            .readers
            .iter()
            .find(|reader| reader.is_owned_by_current_thread())
        {
            return pinned.lock();
        }
        let Some((reserved, others)) = self.readers.split_last() else {
            return self.db.lock();
        };
        if !RESERVED.get() && !others.is_empty() {
            for reader in others {
                if let Some(free) = reader.try_lock() {
                    return free;
                }
            }
            // Every reader this thread may use is busy: wait on one of them, never on the
            // reserved one or on the writer, which may be held for a whole ingest chunk. A thread
            // holding the writer never gets here, so this wait cannot close a cycle with one.
            return others[0].lock();
        }
        if let Some(free) = reserved.try_lock() {
            return free;
        }
        for reader in others {
            if let Some(free) = reader.try_lock() {
                return free;
            }
        }
        // Every reader busy: wait on the reserved one, which only the threads it is kept for hold.
        reserved.lock()
    }
}

/// The writer, held: what [`SqliteStore::connection`] and [`SqliteStore::touch`] hand out.
///
/// A connection, by `Deref`, and a count of how deep the thread holds it. When the outermost hold
/// is let go of, whatever was committed under it is said to the store's subscribers
/// ([`crate::changes`]), while the lock is still held, so commits are told in the order they were
/// made.
pub struct Writer<'a> {
    held: ReentrantMutexGuard<'a, Connection>,
    changes: &'a Changes,
}

impl std::ops::Deref for Writer<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.held
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        self.changes.leave(self.held.total_changes());
    }
}

impl std::fmt::Debug for Writer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Writer")
    }
}

/// A reader held for one thread in one read transaction, for [`SqliteStore::read_pinned`]. The
/// transaction ends when this is dropped, whether the read finished or panicked.
struct Pinned<'a>(ReentrantMutexGuard<'a, Connection>);

impl<'a> Pinned<'a> {
    fn begin(reader: ReentrantMutexGuard<'a, Connection>) -> Result<Self, StoreError> {
        reader.execute_batch("BEGIN").map_err(StoreError::db)?;
        let pinned = Self(reader);
        // A deferred transaction takes its snapshot at its first read, not at `BEGIN`: this is
        // that read, so the moment is now rather than whenever `read` first asks.
        pinned
            .0
            .query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))
            .map_err(StoreError::db)?;
        Ok(pinned)
    }
}

impl Drop for Pinned<'_> {
    fn drop(&mut self) {
        // A read transaction has nothing to keep or lose, and a reader whose `COMMIT` failed is
        // still a connection the next read can use: SQLite ends the transaction either way. Said
        // all the same, because a failure here is not one that should pass unseen.
        if let Err(e) = self.0.execute_batch("COMMIT") {
            log::warn!("a read transaction did not end cleanly: {e}");
        }
    }
}

use crate::contact::{AddressBook, Contact, Origin};
use crate::{OutboxEntry, Settle, Store, Swept, sql};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::Term;
use mail_domain::{
    AccountCaps, Cursor, Draft, DraftId, Filter, Ingest, MailboxRef, Message, MessageId, OutboxId,
    Page, Patch, Property, Query, RemoteIntent, RemoteRef, SendState, SortDir, SyncCursor,
    Template, TemplateId, Thread, ThreadId, ThreadSummary,
};

/// The `thread_summary` column a [`Property`] sorts on, and whether it holds a number.
///
/// Each but `Attachments`, which no menu offers, has an index that matches its `ORDER BY`
/// exactly (`0041_sort_keys.sql`). Subject, sender and size are the newest message's
/// ([`mail_domain::SortFacts`]).
fn sort_column(property: Property) -> (&'static str, Value) {
    match property {
        Property::Date => ("ts.last_date", Value::Text),
        Property::Subject => ("ts.sort_subject", Value::Text),
        Property::From | Property::Sender => ("ts.sort_sender", Value::Text),
        Property::Size => ("ts.size", Value::Int),
        Property::Attachments => ("ts.attachments", Value::Text),
        Property::Pin => ("ts.pin", Value::Text),
        Property::Unread => ("ts.unread", Value::Int),
        Property::Starred => ("ts.starred", Value::Int),
    }
}

/// What a sort column holds, so a cursor's text is bound back as the type the keyset compares
/// against: SQLite orders every integer before every text, so `'9' > 10`.
#[derive(Clone, Copy)]
enum Value {
    Text,
    Int,
}

/// Whether `limit` threads or fewer are in `member`, which is what [`sql::compile_knowing`] starts
/// a search from. Counted only up to one past the limit, so that asking about the Inbox costs
/// that many index entries and not all of them. A count that fails says no, which is the plan
/// that is right for any size and only slow for a small one.
fn few_in(db: &Connection, member: sql::Member<'_>, limit: i64) -> bool {
    let (table, column, value) = match member {
        sql::Member::Mailbox(name) => ("thread_mailbox", "mailbox", name),
        sql::Member::Label(id) => ("thread_label", "label", id),
    };
    let counted = db
        .prepare_cached(&format!(
            "SELECT count(*) FROM (SELECT 1 FROM {table} WHERE {column} = ?1 LIMIT ?2)"
        ))
        .and_then(|mut count| {
            count.query_row(rusqlite::params![value, limit + 1], |r| r.get::<_, i64>(0))
        });
    matches!(counted, Ok(n) if n <= limit)
}

/// The columns a sort orders by, most significant first: its own, then the date, then the
/// thread, so the order is total and two rows that sort alike stay newest first, or oldest first,
/// whichever way the sort runs. The date sorts by itself and the thread alone.
fn order_columns(property: Property) -> Vec<(&'static str, Value)> {
    let tie = [("ts.last_date", Value::Text), ("ts.thread", Value::Text)];
    match property {
        Property::Date => tie.to_vec(),
        other => std::iter::once(sort_column(other)).chain(tie).collect(),
    }
}

/// Encode a keyset position: each order column's value. Opaque to every caller; the format is
/// this module's business.
fn encode_cursor(values: &[String]) -> Cursor {
    Cursor(values.join("\u{1f}"))
}

/// The values of a cursor for `columns`, bound as each column's type. Split from the right, so
/// a subject that somehow holds the separator is still one value: only the first column is ever
/// free text.
fn decode_cursor(
    cursor: &Cursor,
    columns: &[(&'static str, Value)],
) -> Result<Vec<sql::SqlValue>, StoreError> {
    let mut parts: Vec<&str> = cursor.0.rsplitn(columns.len(), '\u{1f}').collect();
    if parts.len() != columns.len() {
        return Err(StoreError::BadCursor);
    }
    parts.reverse();
    parts
        .into_iter()
        .zip(columns)
        .map(|(part, (_, value))| match value {
            Value::Text => Ok(sql::SqlValue::Text(part.to_owned())),
            Value::Int => part
                .parse()
                .map(sql::SqlValue::Int)
                .map_err(|_| StoreError::BadCursor),
        })
        .collect()
}

impl Store for SqliteStore {
    fn followed_folders(&self) -> Result<Vec<MailboxRef>, StoreError> {
        let mut followed = Vec::new();
        for stored in self.list_accounts()? {
            for folder in self.folders(stored.id.clone())? {
                if folder.subscription == mail_domain::Subscription::Subscribed
                    && folder.holds == mail_domain::Holds::Mail
                    && folder.protected().is_none()
                    && folder.special.is_none()
                {
                    followed.push(MailboxRef {
                        account: stored.id.clone(),
                        path: folder.path,
                    });
                }
            }
        }
        Ok(followed)
    }

    fn threads(&self, query: &Query, now: Timestamp) -> Result<Page<ThreadSummary>, StoreError> {
        let db = self.reader();
        let compiled = sql::compile_knowing(&query.filter, now, &|member| {
            few_in(&db, member, sql::FEW_TO_LIST)
        });
        let columns = order_columns(query.sort.property);
        let dir = match query.sort.dir {
            SortDir::Asc => "ASC",
            SortDir::Desc => "DESC",
        };
        let names: Vec<&str> = columns.iter().map(|(name, _)| *name).collect();
        // Keyset, not OFFSET: an offset shifts under the reader when mail arrives mid-scroll,
        // which silently skips or repeats a row. The date and then the thread id break ties,
        // which makes the order total, so a page boundary is never ambiguous.
        let (keyset, mut params): (String, Vec<sql::SqlValue>) = match &query.page.after {
            None => (String::from("1=1"), Vec::new()),
            Some(cursor) => {
                let values = decode_cursor(cursor, &columns)?;
                let cmp = if matches!(query.sort.dir, SortDir::Asc) {
                    ">"
                } else {
                    "<"
                };
                let marks = vec!["?"; values.len()].join(", ");
                (format!("({}) {cmp} ({marks})", names.join(", ")), values)
            }
        };
        let order = names
            .iter()
            .map(|name| format!("{name} {dir}"))
            .collect::<Vec<_>>()
            .join(", ");
        let selected = names
            .iter()
            .enumerate()
            .map(|(at, name)| format!("{name} AS sort_key_{at}"))
            .collect::<Vec<_>>()
            .join(", ");

        let sql_text = format!(
            "SELECT {}, {selected} FROM thread_summary ts WHERE {} AND {} ORDER BY {order} LIMIT ?",
            read::qualified_summary_columns(),
            compiled.where_clause,
            keyset,
        );

        let mut bound: Vec<sql::SqlValue> = compiled.params;
        bound.append(&mut params);
        // One extra row tells us whether another page exists without a second COUNT query.
        let limit = i64::from(query.page.limit);
        bound.push(sql::SqlValue::Int(limit + 1));

        // Cached: a list asks the same page again on every repaint, and the text differs only
        // with the filter and the sort.
        let mut stmt = db.prepare_cached(&sql_text)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(bound.iter().map(|v| match v {
            sql::SqlValue::Text(t) => rusqlite::types::Value::Text(t.clone()),
            sql::SqlValue::Int(i) => rusqlite::types::Value::Integer(*i),
        })))?;

        // Each row's order values as the columns hold them, so the next page resumes from what
        // the keyset compares against, whatever the sort.
        let mut items = Vec::new();
        let mut keys = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(self.read_summary(row)?);
            let mut values = Vec::with_capacity(columns.len());
            for (at, (_, value)) in columns.iter().enumerate() {
                let name = format!("sort_key_{at}");
                values.push(match value {
                    Value::Text => row.get::<_, String>(name.as_str())?,
                    Value::Int => row.get::<_, i64>(name.as_str())?.to_string(),
                });
            }
            keys.push(values);
        }

        let next = if items.len() as i64 > limit {
            items.truncate(limit as usize);
            items
                .len()
                .checked_sub(1)
                .and_then(|last| keys.get(last))
                .map(|values| encode_cursor(values))
        } else {
            None
        };
        Ok(Page { items, next })
    }

    fn terms_with_prefix(&self, prefix: &str, limit: usize) -> Result<Vec<Term>, StoreError> {
        let db = self.reader();
        search::terms_with_prefix(&db, prefix, limit)
    }

    fn top_hits(
        &self,
        filter: &Filter,
        k: usize,
        window: &[ThreadId],
        _now: Timestamp,
    ) -> Result<Vec<(ThreadSummary, f64)>, StoreError> {
        // `now` is unused: the window already answered every clause that reads the clock.
        let db = self.reader();
        search::top_hits(self, &db, filter, k, window)
    }

    fn count(&self, filter: &Filter, now: Timestamp) -> Result<u64, StoreError> {
        let db = self.reader();
        let compiled = sql::compile_knowing(filter, now, &|member| {
            few_in(&db, member, sql::FEW_TO_COUNT)
        });
        let sql_text = format!(
            "SELECT count(*) FROM thread_summary ts WHERE {}",
            compiled.where_clause
        );
        let n: i64 = db.prepare_cached(&sql_text)?.query_row(
            rusqlite::params_from_iter(compiled.params.iter().map(|v| match v {
                sql::SqlValue::Text(t) => rusqlite::types::Value::Text(t.clone()),
                sql::SqlValue::Int(i) => rusqlite::types::Value::Integer(*i),
            })),
            |r| r.get(0),
        )?;
        Ok(n as u64)
    }

    fn thread(&self, id: ThreadId) -> Result<Thread, StoreError> {
        self.load_thread(id)
    }

    fn message(&self, id: MessageId) -> Result<Message, StoreError> {
        let sql_text = format!(
            "SELECT {} FROM messages WHERE id = ?1",
            read::MESSAGE_COLUMNS
        );
        let db = self.reader();
        let mut stmt = db.prepare_cached(&sql_text)?;
        let mut rows = stmt.query(rusqlite::params![id.to_string()])?;
        match rows.next()? {
            Some(row) => self.read_message(&db, row),
            None => Err(StoreError::NoMessage(id)),
        }
    }

    fn apply(&self, _account: AccountId, patch: &Patch, now: Timestamp) -> Result<(), StoreError> {
        self.write_patch(patch, now)
    }

    fn import(
        &self,
        account: AccountId,
        import: mail_domain::Import,
        now: Timestamp,
    ) -> Result<Patch, StoreError> {
        self.write_import(account, import, now)
    }

    fn holds(&self, account: AccountId, key: &mail_domain::MessageKey) -> Result<bool, StoreError> {
        Ok(self.message_by_key(account, key)?.is_some())
    }

    fn ingest_with(
        &self,
        account: AccountId,
        ingest: Ingest,
        rows: &[mail_domain::Row],
        now: Timestamp,
    ) -> Result<crate::Ingested, StoreError> {
        self.write_ingest(account, ingest, rows, now)
    }

    fn refile(
        &self,
        account: AccountId,
        filed: &[(RemoteRef, mail_domain::MailboxRole)],
        now: Timestamp,
    ) -> Result<Patch, StoreError> {
        self.write_refile(account, filed, now)
    }

    fn enqueue(
        &self,
        account: AccountId,
        intent: RemoteIntent,
        undo: &Patch,
        now: Timestamp,
    ) -> Result<Option<OutboxId>, StoreError> {
        self.queue(account, intent, undo, now)
    }

    fn commit(
        &self,
        commit: &mail_domain::Commit,
    ) -> Result<mail_domain::commit::Written, StoreError> {
        self.commit_whole(commit)
    }

    fn outbox_due(
        &self,
        account: AccountId,
        now: Timestamp,
    ) -> Result<Vec<OutboxEntry>, StoreError> {
        self.due(account, now)
    }

    fn outbox_next(
        &self,
        account: AccountId,
        after: Timestamp,
    ) -> Result<Option<Timestamp>, StoreError> {
        self.next_fresh(account, after)
    }

    fn outbox_dispatch(&self, id: OutboxId) -> Result<crate::Dispatch, StoreError> {
        self.dispatch(id)
    }

    fn unfetched(
        &self,
        account: AccountId,
        limit: u32,
    ) -> Result<Vec<mail_domain::RemoteRef>, StoreError> {
        // A message may have several remote addresses; any one of them can fetch the body, so
        // take the first per message rather than returning the same work several times.
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT r.mailbox, r.uidvalidity, r.uid, r.uidl
             FROM messages m
             JOIN remote_map r ON r.message = m.id
             WHERE m.account = ?1 AND m.body_raw IS NULL
             GROUP BY m.id
             ORDER BY m.date DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![account.to_string(), i64::from(limit)],
            remote_columns,
        )?;
        rows.map(|row| remote_from_columns(row?)).collect()
    }

    fn unfetched_in(
        &self,
        mailbox: &MailboxRef,
        since: Option<Timestamp>,
        limit: u32,
    ) -> Result<Vec<RemoteRef>, StoreError> {
        // The address in this mailbox, one per message: a server may hold two copies of one
        // message in one folder, and one fetch fills both.
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT r.mailbox, r.uidvalidity, r.uid, r.uidl
             FROM remote_map r
             JOIN messages m ON m.id = r.message
             WHERE r.account = ?1 AND r.mailbox = ?2 AND m.body_raw IS NULL
               AND (?4 IS NULL OR m.date >= ?4)
             GROUP BY m.id
             ORDER BY m.date DESC, m.id DESC
             LIMIT ?3",
        )?;
        let since = since.map(row::from_time);
        let rows = stmt.query_map(
            rusqlite::params![
                mailbox.account.to_string(),
                mailbox.path,
                i64::from(limit),
                since
            ],
            remote_columns,
        )?;
        rows.map(|row| remote_from_columns(row?)).collect()
    }

    fn unfetched_in_threads(
        &self,
        mailbox: &MailboxRef,
        threads: &[ThreadId],
        limit: u32,
    ) -> Result<Vec<(ThreadId, RemoteRef)>, StoreError> {
        if threads.is_empty() {
            return Ok(Vec::new());
        }
        // `unfetched_in`'s query with the threads as one JSON parameter, as `search` passes a
        // window: one prepared statement whatever the number of threads.
        let ids: Vec<String> = threads.iter().map(ToString::to_string).collect();
        let ids =
            serde_json::to_string(&ids).map_err(|e| StoreError::db(format!("threads: {e}")))?;
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT r.mailbox, r.uidvalidity, r.uid, r.uidl, m.thread
             FROM remote_map r
             JOIN messages m ON m.id = r.message
             WHERE r.account = ?1 AND r.mailbox = ?2 AND m.body_raw IS NULL
               AND m.thread IN (SELECT value FROM json_each(?3))
             GROUP BY m.id
             ORDER BY m.date DESC, m.id DESC
             LIMIT ?4",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![
                mailbox.account.to_string(),
                mailbox.path,
                ids,
                i64::from(limit)
            ],
            |r| Ok((remote_columns(r)?, r.get::<_, String>(4)?)),
        )?;
        rows.map(|row| {
            let (columns, thread) = row?;
            Ok((
                ThreadId::from_uuid(row::uuid("ThreadId", &thread)?),
                remote_from_columns(columns)?,
            ))
        })
        .collect()
    }

    fn cursor(&self, mailbox: &MailboxRef) -> Result<Option<SyncCursor>, StoreError> {
        // `sync_state` has been written by every ingest since the store was created. Nothing
        // had ever read it back, which is why the CONDSTORE path could never start.
        let text: Option<String> = self
            .reader()
            .query_row(
                "SELECT cursor FROM sync_state WHERE account = ?1 AND mailbox = ?2",
                rusqlite::params![mailbox.account.to_string(), mailbox.path],
                |r| r.get(0),
            )
            .optional()?;
        text.map(|t| row::json("SyncCursor", &t)).transpose()
    }

    fn swept(&self, mailbox: &MailboxRef) -> Result<Swept, StoreError> {
        let row: Option<(Option<String>, Option<String>)> = self
            .reader()
            .query_row(
                "SELECT flags_swept_at, expunges_swept_at FROM sync_state
                 WHERE account = ?1 AND mailbox = ?2",
                rusqlite::params![mailbox.account.to_string(), mailbox.path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((flags, expunges)) = row else {
            return Ok(Swept::default());
        };
        Ok(Swept {
            flags: flags
                .map(|text| row::time("sync_state.flags_swept_at", &text))
                .transpose()?,
            expunges: expunges
                .map(|text| row::time("sync_state.expunges_swept_at", &text))
                .transpose()?,
        })
    }

    fn mark_flags_swept(&self, mailbox: &MailboxRef, at: Timestamp) -> Result<(), StoreError> {
        self.connection().execute(
            "UPDATE sync_state SET flags_swept_at = ?3 WHERE account = ?1 AND mailbox = ?2",
            rusqlite::params![
                mailbox.account.to_string(),
                mailbox.path,
                row::from_time(at)
            ],
        )?;
        Ok(())
    }

    fn mark_expunges_swept(&self, mailbox: &MailboxRef, at: Timestamp) -> Result<(), StoreError> {
        self.connection().execute(
            "UPDATE sync_state SET expunges_swept_at = ?3 WHERE account = ?1 AND mailbox = ?2",
            rusqlite::params![
                mailbox.account.to_string(),
                mailbox.path,
                row::from_time(at)
            ],
        )?;
        Ok(())
    }

    fn held_through(&self, mailbox: &MailboxRef) -> Result<Option<SyncCursor>, StoreError> {
        let text: Option<Option<String>> = self
            .reader()
            .query_row(
                "SELECT held_through FROM sync_state WHERE account = ?1 AND mailbox = ?2",
                rusqlite::params![mailbox.account.to_string(), mailbox.path],
                |r| r.get(0),
            )
            .optional()?;
        text.flatten()
            .map(|t| row::json("SyncCursor", &t))
            .transpose()
    }

    fn mark_held_through(
        &self,
        mailbox: &MailboxRef,
        through: &SyncCursor,
    ) -> Result<(), StoreError> {
        self.connection().execute(
            "UPDATE sync_state SET held_through = ?3 WHERE account = ?1 AND mailbox = ?2",
            rusqlite::params![
                mailbox.account.to_string(),
                mailbox.path,
                row::to_json("SyncCursor", through)?
            ],
        )?;
        Ok(())
    }

    fn unreadable_since(
        &self,
        mailbox: &MailboxRef,
        since: Timestamp,
    ) -> Result<Vec<RemoteRef>, StoreError> {
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT remote FROM unreadable
             WHERE account = ?1 AND mailbox = ?2 AND tried_at >= ?3",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![
                mailbox.account.to_string(),
                mailbox.path,
                row::from_time(since)
            ],
            |r| r.get::<_, String>(0),
        )?;
        rows.map(|text| row::json("RemoteRef", &text?)).collect()
    }

    fn mark_unreadable(
        &self,
        mailbox: &MailboxRef,
        remotes: &[RemoteRef],
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let db = self.connection();
        let tx = db.unchecked_transaction()?;
        for remote in remotes {
            tx.prepare_cached(
                "INSERT INTO unreadable (account, mailbox, remote, tried_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(account, mailbox, remote) DO UPDATE SET tried_at = excluded.tried_at",
            )?
            .execute(rusqlite::params![
                mailbox.account.to_string(),
                mailbox.path,
                row::to_json("RemoteRef", remote)?,
                row::from_time(at)
            ])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn server_sizes_at(
        &self,
        account: AccountId,
        remotes: &[RemoteRef],
    ) -> Result<Vec<(RemoteRef, u64)>, StoreError> {
        let mut sizes = Vec::new();
        for (remote, message) in self.read_held_at(account, remotes)? {
            let size: i64 = self.reader().query_row(
                "SELECT server_size FROM messages WHERE id = ?1",
                rusqlite::params![message.to_string()],
                |r| r.get(0),
            )?;
            if size > 0 {
                sizes.push((remote, u64::try_from(size).unwrap_or(u64::MAX)));
            }
        }
        Ok(sizes)
    }

    fn put_caps(
        &self,
        account: AccountId,
        caps: &AccountCaps,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let was_keywords = self.labels_as_keywords(account.clone())?;
        // What was observed, with what the person picked laid over it: a refresh replaces the
        // first and keeps the second. One transaction, so a pick made meanwhile is not lost.
        {
            let db = self.touch(Topics::ACCOUNTS);
            let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
            account_prefs::write_caps(&tx, &account, caps, &row::from_time(now))?;
            tx.commit()?;
        }
        // Judged on what is stored, which has the person's say over it: a server that takes
        // keywords is not asked for them unless they chose to keep their labels there.
        if !was_keywords && self.labels_as_keywords(account.clone())? {
            self.push_keyword_labels(account, now)?;
        }
        Ok(())
    }

    fn placed(&self, message: MessageId) -> Result<Vec<mail_domain::Placed>, StoreError> {
        self.load_placed(message)
    }

    fn placing(&self, message: MessageId) -> Result<mail_domain::Placing, StoreError> {
        self.load_placing(message)
    }

    fn unplaced_into(
        &self,
        account: AccountId,
        message: MessageId,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .unplaced_of(account, message)?
            .and_then(|unplaced| unplaced.mailbox))
    }

    fn remotes_of(&self, message: MessageId) -> Result<Vec<RemoteRef>, StoreError> {
        let account = self.message(message)?.account;
        self.refs_for(account, &[message])
    }

    fn hold_part(
        &self,
        message: MessageId,
        section: &mail_domain::Section,
        blob: mail_domain::BlobId,
        size: u64,
    ) -> Result<(), StoreError> {
        // The writer for the read too, so no other write to the attachments lands between it
        // and this one.
        let db = self.touch(Topics::SUMMARIES);
        let mut held_message = self.message(message)?;
        held(&mut held_message.attachments, message, section, blob, size)?;
        db.execute(
            "UPDATE messages SET attachments = ?2, size = max(?3, server_size) WHERE id = ?1",
            rusqlite::params![
                message.to_string(),
                row::to_json("attachments", &held_message.attachments)?,
                i64::try_from(held_message.size()).unwrap_or(i64::MAX),
            ],
        )?;
        Ok(())
    }

    fn hold_server_sizes(&self, sizes: &[(MessageId, u64)]) -> Result<(), StoreError> {
        if sizes.is_empty() {
            return Ok(());
        }
        let db = self.touch(Topics::SUMMARIES);
        let tx = db.unchecked_transaction()?;
        for (message, size) in sizes {
            // Bytes held in an `INTEGER`, which is signed: nothing is past `i64::MAX`.
            let size = i64::try_from(*size).unwrap_or(i64::MAX);
            tx.prepare_cached(
                "UPDATE messages SET server_size = ?2, size = max(size, ?2) WHERE id = ?1",
            )?
            .execute(rusqlite::params![message.to_string(), size])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn remote_parts_in(
        &self,
        mailbox: &MailboxRef,
        limit: u32,
    ) -> Result<Vec<crate::RemotePart>, StoreError> {
        self.read_remote_parts(mailbox, limit)
    }

    fn offline(&self, account: AccountId) -> Result<crate::Offline, StoreError> {
        self.read_offline(account)
    }

    fn held_at(
        &self,
        account: AccountId,
        remotes: &[RemoteRef],
    ) -> Result<Vec<(RemoteRef, MessageId)>, StoreError> {
        self.read_held_at(account, remotes)
    }

    fn mark_found(
        &self,
        account: AccountId,
        messages: &[MessageId],
        now: Timestamp,
    ) -> Result<(), StoreError> {
        self.write_found(account, messages, now)
    }

    fn found_in(&self, threads: &[ThreadId]) -> Result<Vec<ThreadId>, StoreError> {
        self.read_found_in(threads)
    }

    fn remote_refs(&self, mailbox: &MailboxRef) -> Result<Vec<RemoteRef>, StoreError> {
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT mailbox, uidvalidity, uid, uidl FROM remote_map
             WHERE account = ?1 AND mailbox = ?2",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![mailbox.account.to_string(), mailbox.path],
            remote_columns,
        )?;
        let mut held: Vec<RemoteRef> = rows
            .map(|row| remote_from_columns(row?))
            .collect::<Result<_, _>>()?;
        drop(stmt);
        // A message deleted forever here is still held there until the server says otherwise.
        held.extend(self.destroyed_in(mailbox)?);
        Ok(held)
    }

    fn remap(
        &self,
        account: AccountId,
        from: &RemoteRef,
        to: &RemoteRef,
    ) -> Result<(), StoreError> {
        self.write_remap(account, from, to)
    }

    fn copied(
        &self,
        account: AccountId,
        from: &RemoteRef,
        to: &RemoteRef,
    ) -> Result<(), StoreError> {
        self.write_copied(account, from, to)
    }

    fn unmap(
        &self,
        account: AccountId,
        remote: &RemoteRef,
        into: Option<&str>,
    ) -> Result<(), StoreError> {
        self.write_unmap(account, remote, into)
    }

    fn unplaced_pass(&self, account: AccountId, synced: &[String]) -> Result<(), StoreError> {
        self.count_unplaced_pass(account, synced)
    }

    fn draft(&self, id: DraftId) -> Result<Draft, StoreError> {
        self.load_draft(id)
    }

    fn drafts(&self, account: AccountId) -> Result<Vec<Draft>, StoreError> {
        self.load_drafts(account)
    }

    fn set_send_state(
        &self,
        id: DraftId,
        state: &SendState,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        SqliteStore::set_send_state(self, id, state, now)
    }

    fn template(&self, id: TemplateId) -> Result<Template, StoreError> {
        self.load_template(id)
    }

    fn templates(&self, account: AccountId) -> Result<Vec<Template>, StoreError> {
        self.load_templates(account)
    }

    fn put_template(&self, template: &Template) -> Result<(), StoreError> {
        self.write_template(template)
    }

    fn delete_template(&self, id: TemplateId) -> Result<(), StoreError> {
        self.remove_template(id)
    }

    fn views(&self) -> Result<Vec<mail_domain::View>, StoreError> {
        self.load_views()
    }

    fn follow_ups(&self) -> Result<Vec<ThreadSummary>, StoreError> {
        self.load_follow_ups()
    }

    fn record_opened(&self, thread: ThreadId, at: Timestamp) -> Result<(), StoreError> {
        self.write_opened(thread, at)
    }

    fn opened(&self) -> Result<Vec<ThreadSummary>, StoreError> {
        self.load_opened()
    }

    fn put_view(&self, view: &mail_domain::View) -> Result<(), StoreError> {
        self.write_view(view)
    }

    fn delete_view(&self, id: mail_domain::ViewId) -> Result<(), StoreError> {
        self.remove_view(id)
    }

    fn labels(&self, account: AccountId) -> Result<Vec<mail_domain::Label>, StoreError> {
        // The inherent method of the same name, which the search box already calls.
        SqliteStore::labels(self, account)
    }

    fn rules(&self, account: AccountId) -> Result<Vec<mail_domain::Rule>, StoreError> {
        self.load_rules(account)
    }

    fn put_rule(&self, rule: &mail_domain::Rule) -> Result<(), StoreError> {
        self.write_rule(rule)
    }

    fn delete_rule(&self, id: mail_domain::RuleId) -> Result<(), StoreError> {
        self.remove_rule(id)
    }

    fn vacation(&self, account: AccountId) -> Result<Option<mail_domain::Vacation>, StoreError> {
        self.load_vacation(account)
    }

    fn put_vacation(
        &self,
        account: AccountId,
        vacation: Option<&mail_domain::Vacation>,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        self.write_vacation(account, vacation, now)
    }

    fn folders(&self, account: AccountId) -> Result<Vec<mail_domain::Folder>, StoreError> {
        self.read_folders(account)
    }

    fn put_folders(
        &self,
        account: AccountId,
        listed: Vec<mail_domain::Folder>,
    ) -> Result<(), StoreError> {
        self.write_folders(account, listed)
    }

    fn folder_contents(
        &self,
        mailbox: &MailboxRef,
    ) -> Result<mail_domain::FolderContents, StoreError> {
        self.contents(mailbox)
    }

    fn addressed_in(
        &self,
        mailbox: &MailboxRef,
        messages: &[MessageId],
    ) -> Result<Vec<MessageId>, StoreError> {
        self.addressed(mailbox, messages)
    }

    fn outbox_settle(
        &self,
        id: OutboxId,
        settle: Settle,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        self.settle(id, settle, now)
    }

    fn receipt_answer(
        &self,
        message: MessageId,
    ) -> Result<Option<mail_domain::ReceiptAnswer>, StoreError> {
        self.load_receipt_answer(message)
    }

    fn answer_receipt(
        &self,
        message: MessageId,
        answer: mail_domain::ReceiptAnswer,
        now: Timestamp,
    ) -> Result<mail_domain::ReceiptAnswer, StoreError> {
        self.write_receipt_answer(message, answer, now)
    }

    fn invite_answer(
        &self,
        message: MessageId,
    ) -> Result<Option<mail_domain::InviteAnswer>, StoreError> {
        self.load_invite_answer(message)
    }

    fn answer_invite(&self, answer: &mail_domain::InviteAnswer) -> Result<(), StoreError> {
        self.write_invite_answer(answer)
    }

    fn pgp_keys(&self) -> Result<Vec<mail_domain::PgpKey>, StoreError> {
        self.load_pgp_keys()
    }

    fn pgp_key(
        &self,
        fingerprint: email_crypto::openpgp::Fingerprint,
    ) -> Result<Option<mail_domain::PgpKey>, StoreError> {
        self.load_pgp_key(fingerprint)
    }

    fn pgp_keys_for(&self, address: &str) -> Result<Vec<mail_domain::PgpKey>, StoreError> {
        self.load_pgp_keys_for(address)
    }

    fn pgp_keys_by_id(
        &self,
        id: email_crypto::openpgp::KeyId,
    ) -> Result<Vec<mail_domain::PgpKey>, StoreError> {
        self.load_pgp_keys_by_id(id)
    }

    fn put_pgp_key(&self, key: mail_domain::PgpKey) -> Result<mail_domain::PgpKey, StoreError> {
        self.write_pgp_key(key)
    }

    fn set_pgp_trust(
        &self,
        fingerprint: email_crypto::openpgp::Fingerprint,
        trust: mail_domain::KeyTrust,
    ) -> Result<(), StoreError> {
        self.write_pgp_trust(fingerprint, trust)
    }

    fn delete_pgp_key(
        &self,
        fingerprint: email_crypto::openpgp::Fingerprint,
    ) -> Result<bool, StoreError> {
        self.remove_pgp_key(fingerprint)
    }

    fn autocrypt_peer(
        &self,
        address: &str,
    ) -> Result<Option<mail_domain::AutocryptPeer>, StoreError> {
        self.load_autocrypt_peer(address)
    }

    fn put_autocrypt_peer(&self, peer: &mail_domain::AutocryptPeer) -> Result<(), StoreError> {
        self.write_autocrypt_peer(peer)
    }

    fn smime_certs(&self) -> Result<Vec<mail_domain::SmimeCert>, StoreError> {
        self.load_smime_certs()
    }

    fn smime_cert(
        &self,
        fingerprint: email_crypto::smime::Fingerprint,
    ) -> Result<Option<mail_domain::SmimeCert>, StoreError> {
        self.load_smime_cert(fingerprint)
    }

    fn smime_certs_for(&self, address: &str) -> Result<Vec<mail_domain::SmimeCert>, StoreError> {
        self.load_smime_certs_for(address)
    }

    fn put_smime_cert(
        &self,
        cert: mail_domain::SmimeCert,
    ) -> Result<mail_domain::SmimeCert, StoreError> {
        self.write_smime_cert(cert)
    }

    fn set_smime_trust(
        &self,
        fingerprint: email_crypto::smime::Fingerprint,
        trust: mail_domain::KeyTrust,
    ) -> Result<(), StoreError> {
        self.write_smime_trust(fingerprint, trust)
    }

    fn delete_smime_cert(
        &self,
        fingerprint: email_crypto::smime::Fingerprint,
    ) -> Result<bool, StoreError> {
        self.remove_smime_cert(fingerprint)
    }

    fn contacts_matching(&self, typed: &str, k: usize) -> Result<Vec<Contact>, StoreError> {
        self.contacts_like(typed, k)
    }

    fn contact(&self, address: &str) -> Result<Option<Contact>, StoreError> {
        self.one_contact(address)
    }

    fn contacts(&self) -> Result<Vec<Contact>, StoreError> {
        self.every_contact()
    }

    fn put_contact(
        &self,
        address: &str,
        name: Option<&str>,
        origin: &Origin,
    ) -> Result<Contact, StoreError> {
        self.give_contact(address, name, origin)
    }

    fn delete_contact(&self, address: &str) -> Result<bool, StoreError> {
        self.drop_contact(address)
    }

    fn vips(&self) -> Result<Vec<crate::Vip>, StoreError> {
        self.every_vip()
    }

    fn put_vip(&self, address: &str, name: Option<&str>) -> Result<crate::Vip, StoreError> {
        self.mark_vip(address, name)
    }

    fn delete_vip(&self, address: &str) -> Result<bool, StoreError> {
        self.unmark_vip(address)
    }

    fn address_book(&self, url: &str) -> Result<Option<AddressBook>, StoreError> {
        self.read_book(url)
    }

    fn put_address_book(&self, book: &AddressBook) -> Result<(), StoreError> {
        self.write_book(book)
    }

    fn address_books(&self) -> Result<Vec<AddressBook>, StoreError> {
        self.every_book()
    }

    fn groups(&self) -> Result<Vec<crate::Group>, StoreError> {
        self.every_group()
    }

    fn group(&self, id: &crate::GroupId) -> Result<Option<crate::Group>, StoreError> {
        self.one_group(id)
    }

    fn put_group(&self, group: &crate::Group) -> Result<(), StoreError> {
        self.write_group(group)
    }

    fn delete_group(&self, id: &crate::GroupId) -> Result<bool, StoreError> {
        self.drop_group(id)
    }

    fn cards(&self) -> Result<Vec<crate::PersonCard>, StoreError> {
        self.every_card()
    }

    fn card(&self, id: &crate::CardId) -> Result<Option<crate::PersonCard>, StoreError> {
        self.one_card(id)
    }

    fn card_of(&self, address: &str) -> Result<Option<crate::PersonCard>, StoreError> {
        self.card_listing(address)
    }

    fn put_card(&self, card: &crate::PersonCard) -> Result<(), StoreError> {
        self.write_card(card)
    }

    fn delete_card(&self, id: &crate::CardId) -> Result<bool, StoreError> {
        self.drop_card(id)
    }
}

/// The four `remote_map` columns that address a message, as `unfetched` selects them.
type RemoteColumns = crate::remote_row::Columns;

pub(super) fn remote_columns(r: &rusqlite::Row<'_>) -> rusqlite::Result<RemoteColumns> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
}

pub(super) fn remote_from_columns(columns: RemoteColumns) -> Result<RemoteRef, StoreError> {
    crate::remote_row::remote(columns)
}
