use std::fs;
use std::time::{Duration, SystemTime};

use super::*;
use crate::fixture::{self, at, committed, id, open};
use crate::{Store, Write};

const HOUR_MS: i64 = 60 * 60 * 1000;

/// Bytes past the inline limit that do not compress, as an image or an archive would not: they are
/// kept as they are, in a file.
fn large() -> Vec<u8> {
    noise(INLINE_MAX + 1)
}

/// `n` bytes from a fixed xorshift, so a test is the same every run.
fn noise(n: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..n)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect()
}

/// `n` bytes of text made of words, which compresses as mail does.
fn prose(n: usize) -> Vec<u8> {
    const WORDS: [&str; 12] = [
        "the", "meeting", "moved", "to", "thursday", "please", "find", "attached", "report",
        "regards", "budget", "quarter",
    ];
    let picks = noise(n);
    let mut text = Vec::with_capacity(n + 16);
    for pick in picks {
        if text.len() >= n {
            break;
        }
        text.extend_from_slice(WORDS[usize::from(pick) % WORDS.len()].as_bytes());
        text.push(if pick % 9 == 0 { b'\n' } else { b' ' });
    }
    text.truncate(n);
    text
}

/// How many bytes the blob is kept in, and whether in a file.
async fn kept(store: &Store, hash: &BlobHash) -> (i64, bool) {
    let mut r = store.read().await.unwrap();
    let inline: Option<i64> =
        sqlx::query_scalar("SELECT length(bytes) FROM blob_inline WHERE hash = ?")
            .bind(codec::hash_blob(hash))
            .fetch_optional(r.connection())
            .await
            .unwrap();
    match inline {
        Some(length) => (length, false),
        None => {
            let file = file_of(r.blobs(), hash);
            (
                i64::try_from(fs::metadata(file).unwrap().len()).unwrap(),
                true,
            )
        }
    }
}

/// The file the blob `hash` is kept in.
async fn file(store: &Store, hash: &BlobHash) -> std::path::PathBuf {
    let r = store.read().await.unwrap();
    file_of(r.blobs(), hash)
}

async fn put_committed(store: &Store, bytes: &[u8]) -> BlobHash {
    committed!(store, w => put(&mut w, bytes).await.unwrap()).0
}

async fn age(store: &Store, hash: &BlobHash, stored_at: i64) {
    let mut w = store.write().await.unwrap();
    sqlx::query("UPDATE blob SET stored_at = ? WHERE hash = ?")
        .bind(stored_at)
        .bind(codec::hash_blob(hash))
        .execute(w.connection())
        .await
        .unwrap();
    w.commit().await.unwrap();
}

fn old_file(path: &Path) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1000))
        .unwrap();
}

async fn count(store: &Store) -> i64 {
    let mut r = store.read().await.unwrap();
    sqlx::query_scalar("SELECT count(*) FROM blob")
        .fetch_one(r.connection())
        .await
        .unwrap()
}

async fn sweep_at(store: &Store, now: Timestamp) -> Swept {
    committed!(store, w => sweep(&mut w, now).await.unwrap()).0
}

async fn name_by_outbox(w: &mut Write, hash: &BlobHash) {
    sqlx::query("INSERT INTO outbox (account, kind, op, raw, next_attempt, created_at, undo) VALUES ('ada', 'fetch_caps', '{}', ?, 0, 0, '{}')")
        .bind(codec::hash_blob(hash))
        .execute(w.connection())
        .await
        .unwrap();
}

#[tokio::test]
async fn small_bytes_live_in_the_row_and_large_ones_in_a_file() {
    let (_dir, store) = open().await;
    let small = put_committed(&store, b"hello").await;
    let big_bytes = large();
    let big = put_committed(&store, &big_bytes).await;

    let mut r = store.read().await.unwrap();
    assert_eq!(get(&mut r, &small).await.unwrap(), Some(b"hello".to_vec()));
    assert_eq!(get(&mut r, &big).await.unwrap(), Some(big_bytes.clone()));
    assert!(!kept(&store, &small).await.1);
    assert!(kept(&store, &big).await.1);
    assert_eq!(
        size(&mut r, &big).await.unwrap(),
        Some(big_bytes.len() as u64)
    );
    assert_eq!(
        head(&mut r, &big, 10).await.unwrap(),
        Some(big_bytes[..10].to_vec())
    );
    assert_eq!(head(&mut r, &small, 2).await.unwrap(), Some(b"he".to_vec()));
    let unknown = BlobHash::from_bytes([9; 32]);
    assert_eq!(get(&mut r, &unknown).await.unwrap(), None);
    assert!(exists(&mut r, &small).await.unwrap());
    assert!(!exists(&mut r, &unknown).await.unwrap());
}

#[tokio::test]
async fn the_same_bytes_put_twice_are_one_row() {
    let (_dir, store) = open().await;
    let first = put_committed(&store, b"same").await;
    let second = put_committed(&store, b"same").await;
    assert_eq!(first, second);
    assert_eq!(count(&store).await, 1);
}

#[tokio::test]
async fn a_blob_that_a_row_names_survives_the_sweep() {
    let (_dir, store) = open().await;
    fixture::add(&store, &id("ada"), "ada@example.test").await;
    let hash = put_committed(&store, b"named").await;
    committed!(store, w => name_by_outbox(&mut w, &hash).await);
    age(&store, &hash, 0).await;
    let swept = sweep_at(&store, at(100 * HOUR_MS)).await;
    assert_eq!(swept, Swept::default());
    assert_eq!(count(&store).await, 1);
}

#[tokio::test]
async fn an_unnamed_blob_past_the_grace_goes_with_its_file_and_a_young_one_stays() {
    let (_dir, store) = open().await;
    let big_bytes = large();
    let old_big = put_committed(&store, &big_bytes).await;
    let old_small = put_committed(&store, b"old").await;
    let young = put_committed(&store, b"young").await;
    let file = file(&store, &old_big).await;
    old_file(&file);
    age(&store, &old_big, 0).await;
    age(&store, &old_small, 0).await;
    age(&store, &young, 99 * HOUR_MS + 30 * 60 * 1000).await;

    let swept = sweep_at(&store, at(100 * HOUR_MS)).await;
    assert_eq!(swept.blobs, 2);
    assert_eq!(swept.bytes, big_bytes.len() as u64 + 3);
    assert_eq!(swept.files, 1);
    assert!(!file.exists());
    let mut r = store.read().await.unwrap();
    assert!(!exists(&mut r, &old_big).await.unwrap());
    assert!(!exists(&mut r, &old_small).await.unwrap());
    assert!(exists(&mut r, &young).await.unwrap());
}

#[tokio::test]
async fn a_file_that_no_row_names_goes_once_it_is_old() {
    let (dir, store) = open().await;
    let stray = dir.path().join("blobs").join("ab");
    fs::create_dir_all(&stray).unwrap();
    let orphan = stray.join("c".repeat(62));
    let young = stray.join("d".repeat(62));
    let part = stray.join(".tmpHALF");
    for file in [&orphan, &young, &part] {
        fs::write(file, b"x").unwrap();
    }
    old_file(&orphan);
    old_file(&part);

    let swept = sweep_at(&store, Timestamp::now()).await;
    assert_eq!(swept.files, 2);
    assert!(!orphan.exists() && !part.exists());
    assert!(young.exists());
}

#[tokio::test]
async fn a_file_that_a_row_names_stays_however_old() {
    let (_dir, store) = open().await;
    fixture::add(&store, &id("ada"), "ada@example.test").await;
    let hash = put_committed(&store, &large()).await;
    committed!(store, w => name_by_outbox(&mut w, &hash).await);
    let file = file(&store, &hash).await;
    old_file(&file);
    age(&store, &hash, 0).await;
    assert_eq!(sweep_at(&store, Timestamp::now()).await, Swept::default());
    assert!(file.exists());
}

#[tokio::test]
async fn text_is_kept_compressed_and_read_back_as_it_was_put() {
    let (_dir, store) = open().await;
    // Small enough compressed to live in its row, and large enough compressed to need a file.
    for n in [20_000, 400_000] {
        let bytes = prose(n);
        let hash = put_committed(&store, &bytes).await;
        let (kept, _) = kept(&store, &hash).await;
        assert!(
            kept * 2 < i64::try_from(n).unwrap(),
            "{n} bytes kept as {kept}"
        );
        let mut r = store.read().await.unwrap();
        assert_eq!(get(&mut r, &hash).await.unwrap(), Some(bytes.clone()));
        assert_eq!(
            head(&mut r, &hash, 100).await.unwrap(),
            Some(bytes[..100].to_vec())
        );
        assert_eq!(size(&mut r, &hash).await.unwrap(), Some(n as u64));
        assert_eq!(hash, BlobHash::of(&bytes));
    }
}

#[tokio::test]
async fn bytes_that_do_not_compress_cost_only_a_few_bytes_more() {
    let (_dir, store) = open().await;
    let bytes = noise(100_000);
    let hash = put_committed(&store, &bytes).await;
    let (kept, in_file) = kept(&store, &hash).await;
    assert!(in_file);
    assert!((100_000..100_100).contains(&kept), "kept as {kept}");
    let mut r = store.read().await.unwrap();
    assert_eq!(get(&mut r, &hash).await.unwrap(), Some(bytes));
}

#[tokio::test]
async fn a_damaged_compressed_blob_is_an_error_not_more_bytes_than_it_had() {
    let (_dir, store) = open().await;
    let bytes = prose(20_000);
    let hash = put_committed(&store, &bytes).await;
    // The row says the blob is shorter than its bytes decompress to.
    let ((), _) = committed!(store, w => {
        sqlx::query("UPDATE blob SET size = 10 WHERE hash = ?")
            .bind(codec::hash_blob(&hash))
            .execute(w.connection())
            .await
            .unwrap();
    });
    let mut r = store.read().await.unwrap();
    assert!(get(&mut r, &hash).await.is_err());
}

#[tokio::test]
async fn a_daily_sweep_runs_once_in_a_day_and_again_after_it() {
    let (_dir, store) = open().await;
    let now = Timestamp::now();
    let hour = jiff::SignedDuration::from_hours(1);
    assert!(sweep_daily(&store, now).await.unwrap().is_some());
    assert!(sweep_daily(&store, now + hour).await.unwrap().is_none());
    assert!(
        sweep_daily(&store, now + hour * 25)
            .await
            .unwrap()
            .is_some()
    );
}

/// A message that says `text` and carries `part` as a base64 attachment.
fn message_with(text: &str, part: &[u8]) -> Vec<u8> {
    let form = cut::Form {
        width: 76,
        crlf: true,
        tail: true,
    };
    [
        format!(
            "From: Ada <ada@example.test>\r\nSubject: {text}\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n\
             {text}\r\n--b\r\nContent-Type: image/png; name=plan.png\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n"
        )
        .into_bytes(),
        cut::encoded(part, form),
        b"--b--\r\n".to_vec(),
    ]
    .concat()
}

async fn age_all(store: &Store) {
    let mut w = store.write().await.unwrap();
    sqlx::query("UPDATE blob SET stored_at = 0")
        .execute(w.connection())
        .await
        .unwrap();
    w.commit().await.unwrap();
}

#[tokio::test]
async fn a_long_part_is_kept_once_however_many_messages_carry_it() {
    let (_dir, store) = open().await;
    let plan = noise(100_000);
    let first = message_with("The plan", &plan);
    let second = message_with("Re: The plan", &plan);
    let one = put_committed(&store, &first).await;
    let two = put_committed(&store, &second).await;
    assert_eq!(
        count(&store).await,
        3,
        "two messages and the part they share"
    );
    assert!(
        kept(&store, &one).await.0 < 1_000,
        "the message is kept without its part"
    );

    let mut r = store.read().await.unwrap();
    assert!(exists(&mut r, &BlobHash::of(&plan)).await.unwrap());
    assert_eq!(get(&mut r, &one).await.unwrap(), Some(first.clone()));
    assert_eq!(get(&mut r, &two).await.unwrap(), Some(second));
    assert_eq!(size(&mut r, &one).await.unwrap(), Some(first.len() as u64));
    assert_eq!(
        head(&mut r, &one, 40).await.unwrap(),
        Some(first[..40].to_vec())
    );
    let past = first.len() - 10;
    assert_eq!(
        head(&mut r, &one, past).await.unwrap(),
        Some(first[..past].to_vec()),
        "a head that reaches the part has it put back"
    );
    let before = before_cuts(&mut r, &one, past).await.unwrap().unwrap();
    assert!(
        !before.is_empty() && before.len() < past && first.starts_with(&before),
        "what stands before the part, and no more: {} bytes",
        before.len()
    );
}

#[tokio::test]
async fn a_message_swept_takes_the_parts_that_nothing_else_carries() {
    let (_dir, store) = open().await;
    fixture::add(&store, &id("ada"), "ada@example.test").await;
    let shared = noise(50_000);
    let own: Vec<u8> = noise(60_000).into_iter().rev().collect();
    let kept_one = message_with("Kept", &shared);
    let kept_hash = put_committed(&store, &kept_one).await;
    let gone = put_committed(&store, &message_with("Gone", &shared)).await;
    let alone = put_committed(&store, &message_with("Alone", &own)).await;
    committed!(store, w => name_by_outbox(&mut w, &kept_hash).await);
    age_all(&store).await;

    let swept = sweep_at(&store, at(100 * HOUR_MS)).await;
    assert_eq!(
        swept.blobs, 3,
        "two messages and the part only one of them carried"
    );
    let mut r = store.read().await.unwrap();
    assert!(!exists(&mut r, &gone).await.unwrap());
    assert!(!exists(&mut r, &alone).await.unwrap());
    assert!(!exists(&mut r, &BlobHash::of(&own)).await.unwrap());
    assert!(exists(&mut r, &BlobHash::of(&shared)).await.unwrap());
    assert_eq!(get(&mut r, &kept_hash).await.unwrap(), Some(kept_one));
}
