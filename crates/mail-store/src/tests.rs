//! The skeleton's promises: the schema it migrates to, and how transactions and topics behave.

use mail_domain::{AccountId, ThreadId};
use tempfile::TempDir;

use crate::transaction::sealed::Sealed;
use crate::{Reads, Store, StoreError, migrate};

async fn open() -> (TempDir, Store) {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(&folder.path().join("mail.db")).await.unwrap();
    (folder, store)
}

async fn version(reads: &mut impl Reads) -> i64 {
    sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(reads.connection())
        .await
        .unwrap()
}

async fn add_account(store: &Store, id: &str) -> Result<(), StoreError> {
    let mut write = store.write().await?;
    sqlx::query("INSERT INTO account (id, address, incoming, outgoing, auth, created_at) VALUES (?, ?, '{}', '{}', '{}', 0)")
        .bind(id)
        .bind(format!("{id}@example.org"))
        .execute(write.connection())
        .await?;
    write.touch_account(AccountId::parse(id).unwrap());
    write.commit().await?;
    Ok(())
}

async fn accounts(reads: &mut impl Reads) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM account")
        .fetch_one(reads.connection())
        .await
        .unwrap()
}

#[tokio::test]
async fn an_empty_file_is_brought_to_the_latest_schema_and_reopening_changes_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mail.db");
    let store = Store::open(&path).await.unwrap();
    assert_eq!(
        version(&mut store.read().await.unwrap()).await,
        i64::from(migrate::LATEST)
    );
    add_account(&store, "a").await.unwrap();
    drop(store);
    let store = Store::open(&path).await.unwrap();
    assert_eq!(accounts(&mut store.read().await.unwrap()).await, 1);
}

#[tokio::test]
async fn a_database_from_a_newer_build_is_refused_untouched() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mail.db");
    let store = Store::open(&path).await.unwrap();
    let mut write = store.write().await.unwrap();
    sqlx::raw_sql("PRAGMA user_version = 999")
        .execute(write.connection())
        .await
        .unwrap();
    write.commit().await.unwrap();
    drop(store);
    assert!(matches!(
        Store::open(&path).await,
        Err(StoreError::Migration { version: 999, .. })
    ));
}

#[tokio::test]
async fn every_table_is_strict_and_has_a_rowid_and_there_are_no_triggers() {
    let (_folder, store) = open().await;
    let mut read = store.read().await.unwrap();
    // `PRAGMA table_list`: name, type, ncol, wr (WITHOUT ROWID), strict. The FTS index's own
    // tables are SQLite's, not ours.
    let loose: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_table_list WHERE schema = 'main' AND type = 'table' \
         AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'message_fts_%' AND (strict = 0 OR wr = 1)",
    )
    .fetch_all(read.connection())
    .await
    .unwrap();
    assert_eq!(loose, Vec::<String>::new());
    let triggers: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type = 'trigger'")
            .fetch_one(read.connection())
            .await
            .unwrap();
    assert_eq!(triggers, 0);
}

#[tokio::test]
async fn the_schema_refuses_a_row_its_checks_do_not_allow() {
    let (_folder, store) = open().await;
    add_account(&store, "a").await.unwrap();
    let mut write = store.write().await.unwrap();
    let refused = sqlx::query("INSERT INTO account (id, address, incoming, outgoing, auth, paused, created_at) VALUES ('b', 'b@example.org', '{}', '{}', '{}', 2, 0)")
        .execute(write.connection())
        .await
        .map_err(StoreError::from);
    assert!(
        matches!(refused, Err(StoreError::Conflict { .. })),
        "{refused:?}"
    );
    let taken = sqlx::query("INSERT INTO account (id, address, incoming, outgoing, auth, created_at) VALUES ('a', 'c@example.org', '{}', '{}', '{}', 0)")
        .execute(write.connection())
        .await
        .map_err(StoreError::from);
    assert!(
        matches!(taken, Err(StoreError::Conflict { .. })),
        "{taken:?}"
    );
}

#[tokio::test]
async fn topics_are_said_after_the_commit_and_a_dropped_write_says_nothing() {
    let (_folder, store) = open().await;
    let mut changes = store.subscribe();
    let generation = store.generation();

    let mut write = store.write().await.unwrap();
    sqlx::query("INSERT INTO account (id, address, incoming, outgoing, auth, created_at) VALUES ('a', 'a@example.org', '{}', '{}', '{}', 0)")
        .execute(write.connection())
        .await
        .unwrap();
    write.touch_account(AccountId::parse("a").unwrap());
    drop(write);
    assert!(changes.try_recv().is_err());
    assert_eq!(*generation.borrow(), crate::Generation(0));
    assert_eq!(accounts(&mut store.read().await.unwrap()).await, 0);

    let thread = ThreadId::generate();
    let mut write = store.write().await.unwrap();
    write.touch_thread(thread);
    let said = write.commit().await.unwrap();
    assert!(said.threads.contains(&thread));
    assert_eq!(changes.try_recv().unwrap(), said);
    assert_eq!(*generation.borrow(), crate::Generation(1));

    store.write().await.unwrap().commit().await.unwrap();
    assert!(
        changes.try_recv().is_err(),
        "a commit that touched nothing says nothing"
    );
}

#[tokio::test]
async fn a_snapshot_does_not_see_a_write_committed_after_its_first_read() {
    let (_folder, store) = open().await;
    let mut before = store.read().await.unwrap();
    assert_eq!(accounts(&mut before).await, 0);
    add_account(&store, "a").await.unwrap();
    assert_eq!(accounts(&mut before).await, 0);
    assert_eq!(accounts(&mut store.read().await.unwrap()).await, 1);
}

#[tokio::test]
async fn a_snapshot_cannot_write() {
    let (_folder, store) = open().await;
    let mut read = store.read().await.unwrap();
    let written = sqlx::query("INSERT INTO account (id, address, incoming, outgoing, auth, created_at) VALUES ('a', 'a@example.org', '{}', '{}', '{}', 0)")
        .execute(read.connection())
        .await;
    assert!(written.is_err());
}
