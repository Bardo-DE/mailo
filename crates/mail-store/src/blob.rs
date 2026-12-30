//! Blobs: the tables `blob` and `blob_inline`, and the files beside the database. A blob is bytes
//! named by their BLAKE3 hash; small ones are in their row, larger ones in a file of the store's
//! blob folder, `<hash[..2]>/<hash[2..]>` in hex.
//!
//! Every blob is kept zstd-compressed. Mail compresses about 1.8x; what does not compress (images,
//! archives, PDFs) zstd keeps as raw blocks, a few bytes over the original and read back at the
//! speed of a copy, so there is one way a blob is kept. The hash and size are of the bytes as put,
//! and a caller never sees the compressed form.
//!
//! A message's long base64 parts are kept as blobs of their own (`cut`, the table `blob_cut`):
//! the message is kept without their text, and reading it puts the text back. The same file sent
//! again, forwarded or quoted is then kept once, and it is kept decoded, which compresses
//! better than its base64.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use mail_domain::BlobHash;
use sqlx::Row;
use tempfile::NamedTempFile;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

mod cut;
#[cfg(test)]
mod tests;

const SIZE: &str = include_str!("../sql/blob/size.sql");
const EXISTS: &str = include_str!("../sql/blob/exists.sql");
const INSERT: &str = include_str!("../sql/blob/insert.sql");
const INSERT_INLINE: &str = include_str!("../sql/blob/insert_inline.sql");
const GET: &str = include_str!("../sql/blob/get.sql");
const UNREFERENCED: &str = include_str!("../sql/blob/unreferenced.sql");
const DELETE: &str = include_str!("../sql/blob/delete.sql");
const CUTS: &str = include_str!("../sql/blob/cuts.sql");
const INSERT_CUT: &str = include_str!("../sql/blob/insert_cut.sql");
const FIRST_CUT: &str = include_str!("../sql/blob/first_cut.sql");

/// Bytes at or below this live in SQLite; larger ones go to a file.
///
/// Small parts are mostly `text/plain` alternatives and inline images. Keeping them in the
/// database avoids a syscall per message in a list view, while a 20 MB attachment in a row would
/// make every unrelated query read it.
const INLINE_MAX: usize = 32 * 1024;

/// The zstd level blobs are compressed at. Measured on a mailbox's own blobs (2026-12-13): level 3
/// gives 1.53x, level 9 1.56x and level 19 1.60x at about thirty-five times the time of level 3.
const LEVEL: i32 = 3;

/// `bytes` compressed, as they are kept.
fn compressed(bytes: &[u8]) -> Result<Vec<u8>, StoreError> {
    zstd::bulk::compress(bytes, LEVEL).map_err(io)
}

/// The bytes as put, from the bytes as kept. A blob never decompresses past its recorded `size`,
/// so a damaged one cannot fill memory.
fn decompressed(kept: &[u8], size: usize) -> Result<Vec<u8>, StoreError> {
    zstd::bulk::decompress(kept, size).map_err(io)
}

/// At most the first `limit` bytes as put, decoded from `kept` (a row's bytes or a file) only as
/// far as they reach.
fn head_of(kept: impl std::io::Read, limit: usize) -> Result<Vec<u8>, StoreError> {
    let mut bytes = Vec::new();
    // Past u64::MAX is no limit: every blob is shorter.
    let limit = u64::try_from(limit).unwrap_or(u64::MAX);
    zstd::stream::read::Decoder::new(kept)
        .and_then(|decoder| decoder.take(limit).read_to_end(&mut bytes))
        .map_err(file_missing)?;
    Ok(bytes)
}

/// How long a blob that nothing names, or a file that no row names, is left alone. A blob is
/// written before the row that names it, so a young one is ahead of its reference, not unused.
const GRACE: Duration = Duration::from_secs(60 * 60);

/// What a sweep took back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Swept {
    /// Blob rows deleted.
    pub blobs: u64,
    /// Their size, in bytes.
    pub bytes: u64,
    /// Files deleted that no row named, including the files of the deleted blobs.
    pub files: u64,
}

fn io(error: std::io::Error) -> StoreError {
    StoreError::Io(Arc::new(error))
}

/// Runs blocking file work off the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    #[cfg(any(test, feature = "testing"))]
    let _working = working::Held::new();
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| io(std::io::Error::other(error)))?
}

/// How much file work is waited for in this process, which [`crate::Store::quiet`] counts as the
/// store's: no connection is in use meanwhile.
#[cfg(any(test, feature = "testing"))]
pub(crate) mod working {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static HELD: AtomicUsize = AtomicUsize::new(0);

    /// One piece of work, until it is dropped.
    pub(super) struct Held;

    impl Held {
        pub(super) fn new() -> Self {
            HELD.fetch_add(1, Ordering::SeqCst);
            Self
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            HELD.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Whether any is being waited for.
    pub(crate) fn any() -> bool {
        HELD.load(Ordering::SeqCst) > 0
    }
}

/// Where the file of the blob `hash` is, in `root`.
fn file_of(root: &Path, hash: &BlobHash) -> PathBuf {
    let hex = hash.to_string();
    root.join(&hex[..2]).join(&hex[2..])
}

/// Writes `bytes` to `path` so that a reader sees all of it or none: to a temporary file in the
/// same folder, synced, then renamed.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    // A blob's path is always <folder>/<prefix>/<rest>: it has a parent.
    let folder = path.parent().unwrap_or(Path::new(""));
    fs::create_dir_all(folder).map_err(io)?;
    let mut file = NamedTempFile::new_in(folder).map_err(io)?;
    file.write_all(bytes).map_err(io)?;
    file.as_file().sync_all().map_err(io)?;
    file.persist(path).map_err(|error| io(error.error))?;
    Ok(())
}

/// Stores `bytes` and returns their hash. Bytes already stored are left as they are, so the same
/// bytes put twice are one blob. A message's long base64 parts are put as blobs of their own and
/// cut out of what is kept of it. A file is in place before its row is written, so a crash
/// leaves at worst a file no row names, which the sweep removes.
pub async fn put(write: &mut Write, bytes: &[u8]) -> Result<BlobHash, StoreError> {
    let hash = BlobHash::of(bytes);
    if exists(write, &hash).await? {
        return Ok(hash);
    }
    let owned = bytes.to_vec();
    let (left, cuts) =
        blocking(move || Ok(cut::split(&owned).unwrap_or((owned, Vec::new())))).await?;
    let mut parts = Vec::with_capacity(cuts.len());
    for one in &cuts {
        let part = BlobHash::of(&one.part);
        if !exists(write, &part).await? {
            keep(write, &part, &one.part).await?;
        }
        parts.push(part);
    }
    keep_as(write, &hash, bytes.len(), &left).await?;
    let key = codec::hash_blob(&hash);
    for (one, part) in cuts.iter().zip(&parts) {
        sqlx::query(INSERT_CUT)
            .bind(&key)
            .bind(count(one.at))
            .bind(codec::hash_blob(part))
            .bind(count(one.form.width))
            .bind(one.form.crlf)
            .bind(one.form.tail)
            .execute(write.connection())
            .await?;
    }
    Ok(hash)
}

/// `n` as a column holds it. No slice in memory is longer than i64::MAX bytes.
fn count(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Keeps `bytes` whole as the blob `hash`.
async fn keep(write: &mut Write, hash: &BlobHash, bytes: &[u8]) -> Result<(), StoreError> {
    keep_as(write, hash, bytes.len(), bytes).await
}

/// Keeps `kept`, compressed, as the blob `hash` of `size` bytes as put: in its row when small,
/// else in its file.
async fn keep_as(
    write: &mut Write,
    hash: &BlobHash,
    size: usize,
    kept: &[u8],
) -> Result<(), StoreError> {
    let owned = kept.to_vec();
    let kept = blocking(move || compressed(&owned)).await?;
    let inline = if kept.len() > INLINE_MAX {
        let path = file_of(write.blobs(), hash);
        blocking(move || write_file(&path, &kept)).await?;
        None
    } else {
        Some(kept)
    };
    let key = codec::hash_blob(hash);
    sqlx::query(INSERT)
        .bind(&key)
        .bind(count(size))
        .bind(codec::millis(Timestamp::now()))
        .execute(write.connection())
        .await?;
    if let Some(kept) = inline {
        sqlx::query(INSERT_INLINE)
            .bind(&key)
            .bind(kept)
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// The bytes of the blob, if there is one. [`StoreError::NotFound`] when its file is missing.
pub async fn get(reads: &mut impl Reads, hash: &BlobHash) -> Result<Option<Vec<u8>>, StoreError> {
    let Some(left) = kept(reads, hash).await? else {
        return Ok(None);
    };
    let rows = sqlx::query(CUTS)
        .bind(codec::hash_blob(hash))
        .fetch_all(reads.connection())
        .await?;
    if rows.is_empty() {
        return Ok(Some(left));
    }
    let mut texts = Vec::with_capacity(rows.len());
    for row in &rows {
        let part = codec::hash_from(&row.try_get::<Vec<u8>, _>("part")?)
            .map_err(unreadable("blob part"))?;
        let form = cut::Form {
            width: usize::try_from(row.try_get::<i64, _>("width")?)
                .map_err(|_| broken("a cut's width"))?,
            crlf: row.try_get("crlf")?,
            tail: row.try_get("tail")?,
        };
        let at =
            usize::try_from(row.try_get::<i64, _>("at")?).map_err(|_| broken("a cut's place"))?;
        let bytes = kept(reads, &part)
            .await?
            .ok_or(StoreError::NotFound { what: "blob part" })?;
        texts.push((at, blocking(move || Ok(cut::encoded(&bytes, form))).await?));
    }
    let whole =
        blocking(move || cut::join(&left, &texts).ok_or_else(|| broken("a cut's place"))).await?;
    Ok(Some(whole))
}

/// [`get`], `None` also when the blob is there and cannot be read: its file gone or its bytes
/// damaged. A database that cannot be asked is still an error.
pub async fn readable(
    reads: &mut impl Reads,
    hash: &BlobHash,
) -> Result<Option<Vec<u8>>, StoreError> {
    match get(reads, hash).await {
        Err(StoreError::NotFound { .. } | StoreError::Io(_) | StoreError::Unreadable { .. }) => {
            Ok(None)
        }
        got => got,
    }
}

/// A blob whose kept bytes and cuts do not make what was put.
fn broken(what: &'static str) -> StoreError {
    io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("{what} does not fit the blob kept"),
    ))
}

/// The bytes kept of the blob, decompressed, without its cuts put back.
async fn kept(reads: &mut impl Reads, hash: &BlobHash) -> Result<Option<Vec<u8>>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::hash_blob(hash))
        .fetch_optional(reads.connection())
        .await?;
    let Some(row) = row else { return Ok(None) };
    let size = size_of(&row)?;
    let kept = match row.try_get::<Option<Vec<u8>>, _>("bytes")? {
        Some(bytes) => bytes,
        None => {
            let path = file_of(reads.blobs(), hash);
            blocking(move || fs::read(&path).map_err(file_missing)).await?
        }
    };
    blocking(move || decompressed(&kept, size)).await.map(Some)
}

/// How many bytes a blob row's blob is, as put.
fn size_of(row: &sqlx::sqlite::SqliteRow) -> Result<usize, StoreError> {
    // The schema's CHECK keeps a size at zero or more; one past usize is past any memory anyway.
    Ok(usize::try_from(row.try_get::<i64, _>("size")?).unwrap_or(usize::MAX))
}

/// At most the first `limit` bytes of the blob, if there is one: enough of a raw message for its
/// headers, without reading a large attachment to find them.
pub async fn head(
    reads: &mut impl Reads,
    hash: &BlobHash,
    limit: usize,
) -> Result<Option<Vec<u8>>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::hash_blob(hash))
        .fetch_optional(reads.connection())
        .await?;
    let Some(row) = row else { return Ok(None) };
    let first: Option<i64> = sqlx::query_scalar(FIRST_CUT)
        .bind(codec::hash_blob(hash))
        .fetch_one(reads.connection())
        .await?;
    // Up to its first cut a blob is kept as it was put; a head that reaches a cut is read whole.
    if first.is_some_and(|at| usize::try_from(at).is_ok_and(|at| at < limit)) {
        return Ok(get(reads, hash).await?.map(|mut bytes| {
            bytes.truncate(limit);
            bytes
        }));
    }
    match row.try_get::<Option<Vec<u8>>, _>("bytes")? {
        Some(kept) => head_of(kept.as_slice(), limit).map(Some),
        None => {
            let path = file_of(reads.blobs(), hash);
            blocking(move || {
                let file = fs::File::open(&path).map_err(file_missing)?;
                head_of(file, limit)
            })
            .await
            .map(Some)
        }
    }
}

/// The first bytes of the blob, if there is one, at most `limit` and none past its first cut: a
/// raw message's header section, which every attachment cut out of it follows, without putting
/// the message together.
pub async fn before_cuts(
    reads: &mut impl Reads,
    hash: &BlobHash,
    limit: usize,
) -> Result<Option<Vec<u8>>, StoreError> {
    let first: Option<i64> = sqlx::query_scalar(FIRST_CUT)
        .bind(codec::hash_blob(hash))
        .fetch_one(reads.connection())
        .await?;
    // A cut that fits no usize is past the limit.
    let cut = first.map_or(limit, |at| usize::try_from(at).unwrap_or(limit));
    head(reads, hash, limit.min(cut)).await
}

/// How many bytes the blob is, without reading them.
pub async fn size(reads: &mut impl Reads, hash: &BlobHash) -> Result<Option<u64>, StoreError> {
    let size: Option<i64> = sqlx::query_scalar(SIZE)
        .bind(codec::hash_blob(hash))
        .fetch_optional(reads.connection())
        .await?;
    // The schema's CHECK keeps a size at zero or more.
    Ok(size.map(|size| u64::try_from(size).unwrap_or(0)))
}

/// Whether there is a blob with this hash.
pub async fn exists(reads: &mut impl Reads, hash: &BlobHash) -> Result<bool, StoreError> {
    let row = sqlx::query(EXISTS)
        .bind(codec::hash_blob(hash))
        .fetch_optional(reads.connection())
        .await?;
    Ok(row.is_some())
}

fn file_missing(error: std::io::Error) -> StoreError {
    match error.kind() {
        std::io::ErrorKind::NotFound => StoreError::NotFound { what: "blob file" },
        _ => io(error),
    }
}

/// How often [`sweep_daily`] sweeps.
const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// The file in the blob folder whose modification time is when a sweep last ran: one answer for
/// every process that shares the store.
const SWEPT: &str = ".swept";

/// [`sweep`] in a write of its own, at most once a day whichever process asks: `None` when one
/// ran within the day before `now`. A sweep stamped later than `now` (a clock set back) counts as
/// recent too.
pub async fn sweep_daily(
    store: &crate::Store,
    now: Timestamp,
) -> Result<Option<Swept>, StoreError> {
    let marker = store.blobs.join(SWEPT);
    let at = SystemTime::from(now);
    let ran = blocking({
        let marker = marker.clone();
        move || Ok(fs::metadata(&marker).and_then(|meta| meta.modified()))
    })
    .await?;
    // No marker, or one whose time cannot be read, is a sweep never run.
    if ran.is_ok_and(|ran| ran > at || at.duration_since(ran).is_ok_and(|age| age < SWEEP_EVERY)) {
        return Ok(None);
    }
    let mut write = store.write().await?;
    let swept = sweep(&mut write, now).await?;
    write.commit().await?;
    let root = store.blobs.clone();
    blocking(move || {
        fs::create_dir_all(&root).map_err(io)?;
        fs::write(root.join(SWEPT), now.to_string()).map_err(io)
    })
    .await?;
    Ok(Some(swept))
}

/// Deletes the blobs that no row names and that were stored more than the grace period before
/// `now`, then the files in the blob folder that no row names and that are older than that.
/// Blobs are not shown, so it touches nothing.
pub async fn sweep(write: &mut Write, now: Timestamp) -> Result<Swept, StoreError> {
    let cutoff = now - GRACE;
    let mut swept = Swept::default();
    // A blob deleted frees the parts cut out of it, which the next round finds.
    loop {
        let rows = sqlx::query(UNREFERENCED)
            .bind(codec::millis(cutoff))
            .fetch_all(write.connection())
            .await?;
        if rows.is_empty() {
            break;
        }
        swept = forget(write, &rows, swept).await?;
    }
    // The files of the blobs just deleted are among those no row names. The write holds the
    // writer, so no put is between its file and its row.
    let root = write.blobs().to_owned();
    let before = SystemTime::from(cutoff);
    let old = blocking(move || old_files(&root, before)).await?;
    let mut unnamed = Vec::new();
    for (path, hash) in old {
        let named = match hash {
            Some(hash) => exists(write, &hash).await?,
            None => false,
        };
        if !named {
            unnamed.push(path);
        }
    }
    swept.files = blocking(move || Ok(remove_files(&unnamed))).await?;
    Ok(swept)
}

/// Deletes the blob of each of `rows`, adding them to `swept`.
async fn forget(
    write: &mut Write,
    rows: &[sqlx::sqlite::SqliteRow],
    mut swept: Swept,
) -> Result<Swept, StoreError> {
    for row in rows {
        let hash = codec::hash_from(&row.try_get::<Vec<u8>, _>("hash")?)
            .map_err(unreadable("blob hash"))?;
        let size: i64 = row.try_get("size")?;
        sqlx::query(DELETE)
            .bind(codec::hash_blob(&hash))
            .execute(write.connection())
            .await?;
        swept.blobs += 1;
        // The schema's CHECK keeps a size at zero or more.
        swept.bytes += u64::try_from(size).unwrap_or(0);
    }
    Ok(swept)
}

/// The files in the blob folder last written before `before`, each with the hash its path names
/// (`None` for a file that is not named by one, such as a half-written temporary).
fn old_files(
    root: &Path,
    before: SystemTime,
) -> Result<Vec<(PathBuf, Option<BlobHash>)>, StoreError> {
    let mut found = Vec::new();
    let folders = match fs::read_dir(root) {
        Ok(folders) => folders,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(error) => return Err(io(error)),
    };
    for folder in folders {
        let folder = folder.map_err(io)?.path();
        let Ok(files) = fs::read_dir(&folder) else {
            continue;
        };
        // A folder whose name is not text is not one of ours: no hash is named under it.
        let prefix = folder
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        for file in files {
            let file = file.map_err(io)?;
            let meta = file.metadata().map_err(io)?;
            if !meta.is_file() || meta.modified().map_err(io)? >= before {
                continue;
            }
            let name = file.file_name();
            // A name that is not text is no hash: the file is swept like a half-written one.
            let hash = hash_named(prefix, name.to_str().unwrap_or(""));
            found.push((file.path(), hash));
        }
    }
    Ok(found)
}

/// The hash a file is named by: its folder's two hex characters then its own 62.
fn hash_named(prefix: &str, name: &str) -> Option<BlobHash> {
    let bytes = hex::decode(format!("{prefix}{name}")).ok()?;
    codec::hash_from(&bytes).ok()
}

/// Deletes the files, counting those that went. One that cannot be deleted is left for the next
/// sweep.
fn remove_files(paths: &[PathBuf]) -> u64 {
    paths
        .iter()
        .filter(|path| fs::remove_file(path).is_ok())
        .count() as u64
}
