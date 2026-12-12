use std::fs;
use std::time::{Duration, SystemTime};

use super::*;
use crate::fixture::{self, at, committed, id, open};
use crate::{Store, Write};

const HOUR_MS: i64 = 60 * 60 * 1000;

fn large() -> Vec<u8> {
    (0..INLINE_MAX + 1).map(|i| (i % 251) as u8).collect()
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
    assert_eq!(path(&mut r, &small).await.unwrap(), None);
    assert_eq!(get(&mut r, &big).await.unwrap(), Some(big_bytes.clone()));
    let file = path(&mut r, &big).await.unwrap().unwrap();
    assert_eq!(fs::read(&file).unwrap(), big_bytes);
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
    let file = {
        let mut r = store.read().await.unwrap();
        path(&mut r, &old_big).await.unwrap().unwrap()
    };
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
    let file = {
        let mut r = store.read().await.unwrap();
        path(&mut r, &hash).await.unwrap().unwrap()
    };
    old_file(&file);
    age(&store, &hash, 0).await;
    assert_eq!(sweep_at(&store, Timestamp::now()).await, Swept::default());
    assert!(file.exists());
}

#[tokio::test]
async fn a_put_says_nothing_to_subscribers() {
    let (_dir, store) = open().await;
    let (_, topics) = committed!(store, w => put(&mut w, b"quiet").await.unwrap());
    assert!(topics.is_empty());
}
