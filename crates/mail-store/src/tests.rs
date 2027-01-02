//! The skeleton's promises: the schema it migrates to, and how transactions and topics behave.

use mail_domain::{AccountId, ThreadId, Via};
use tempfile::TempDir;

use crate::testing;
use crate::transaction::sealed::Sealed;
use crate::{Checkpoint, Reads, Store, StoreError, migrate};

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

/// Takes out what the versions after 21 made, for a test that puts a store back to an older one.
async fn as_version_21_left_it(write: &mut crate::Write) {
    sqlx::raw_sql(
        "DROP TABLE draft_original_picture; DROP TABLE draft_original; \
         DROP INDEX message_heard; \
         DROP TABLE junk_sender; DROP TABLE junk_judged; DROP TABLE blocked_sender; \
         ALTER TABLE draft DROP COLUMN failure_said; \
         ALTER TABLE thread DROP COLUMN snooze_said; \
         DROP TABLE card_gone; ALTER TABLE card DROP COLUMN unsent; \
         ALTER TABLE contact DROP COLUMN dismissed_at;",
    )
    .execute(write.connection())
    .await
    .unwrap();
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
async fn an_older_database_holds_its_mail_as_of_unknown_list_until_it_is_read() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mail.db");
    let ada = testing::id("ada");
    let thread = ThreadId::generate();
    let record = testing::record(&ada, thread, 1);
    let store = Store::open(&path).await.unwrap();
    testing::add(&store, &ada, "ada@example.test").await;
    testing::put(&store, std::slice::from_ref(&record)).await;
    // Put back to how version 13 left it.
    let mut write = store.write().await.unwrap();
    as_version_21_left_it(&mut write).await;
    sqlx::raw_sql(
        "DROP INDEX message_reread; ALTER TABLE message DROP COLUMN reread; \
         DROP INDEX message_via_list; DROP INDEX message_via_unread; \
         ALTER TABLE message DROP COLUMN via_list; \
         ALTER TABLE outbox DROP COLUMN begun; DROP TABLE server_owed; DROP TABLE relisting; \
         DROP INDEX not_done_unreadable; DROP INDEX not_done_automatic; ALTER TABLE not_done DROP COLUMN kind; \
         ALTER TABLE not_done DROP COLUMN subject; ALTER TABLE not_done DROP COLUMN folder; \
         ALTER TABLE not_done DROP COLUMN count; ALTER TABLE outbox DROP COLUMN sent_copy; \
         ALTER TABLE outbox DROP COLUMN parked; \
         DROP INDEX folder_role; \
         CREATE UNIQUE INDEX folder_role ON folder(account, role) WHERE role IS NOT NULL; \
         DROP TABLE held_forward; PRAGMA user_version = 13",
    )
    .execute(write.connection())
    .await
    .unwrap();
    write.commit().await.unwrap();
    drop(store);
    assert_eq!(migrate::MIGRATIONS.len(), 27);

    let store = Store::open(&path).await.unwrap();
    let mut read = store.read().await.unwrap();
    assert_eq!(
        crate::message::via_of(&mut read, record.id).await.unwrap(),
        Via::Unknown
    );
    // Held by its headers only: there are no bytes to read it from.
    assert_eq!(
        crate::message::via_unread(&mut read, None, 10)
            .await
            .unwrap(),
        []
    );
}

/// A reply switched off and not yet heard of by an older build is still owed to its server.
#[tokio::test]
async fn a_reply_an_older_build_owed_off_is_still_owed() {
    use mail_logic::rules::server::ServerCopy;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mail.db");
    let ada = testing::id("ada");
    let store = Store::open(&path).await.unwrap();
    testing::add(&store, &ada, "ada@example.test").await;
    let kept = testing::id("grace");
    testing::add(&store, &kept, "grace@example.test").await;
    // Put back to how the version before `server_owed` left it.
    let mut write = store.write().await.unwrap();
    as_version_21_left_it(&mut write).await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP INDEX message_reread; ALTER TABLE message DROP COLUMN reread; \
         DROP TABLE server_owed; \
         CREATE TABLE vacation_off (account TEXT PRIMARY KEY REFERENCES account(id) ON DELETE CASCADE) STRICT; \
         INSERT INTO vacation_off (account) VALUES ('{}'); \
         INSERT INTO vacation (account, vacation, updated_at) VALUES ('{}', '{{}}', 0); \
         PRAGMA user_version = 18",
        ada.as_str(),
        kept.as_str(),
    )))
    .execute(write.connection())
    .await
    .unwrap();
    write.commit().await.unwrap();
    drop(store);

    let store = Store::open(&path).await.unwrap();
    let mut read = store.read().await.unwrap();
    let owed = crate::owed::owed(&mut read, &ada, ServerCopy::Reply)
        .await
        .unwrap();
    assert!(owed.is_some_and(|owed| owed.refused.is_none()));
    assert_eq!(
        crate::owed::owed(&mut read, &kept, ServerCopy::Reply)
            .await
            .unwrap(),
        None,
        "one that is on is not said to be owed"
    );
    // The server may be running either, so neither is let go of as one it never had.
    for account in [&ada, &kept] {
        let taken = crate::owed::ever_taken(&mut read, account, ServerCopy::Reply);
        assert!(taken.await.unwrap(), "{account}");
    }
    assert_eq!(
        crate::owed::owed(&mut read, &ada, ServerCopy::Rules)
            .await
            .unwrap(),
        None
    );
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
        Err(StoreError::TooNew { found: 999, .. })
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
         AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'message_fts_%' AND name NOT LIKE 'attachment_fts_%' AND (strict = 0 OR wr = 1)",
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

/// The size of the `-wal` file beside the database, zero when there is none.
fn log_size(store: &Store) -> u64 {
    let mut log = store.path().as_os_str().to_owned();
    log.push("-wal");
    std::fs::metadata(log).map_or(0, |meta| meta.len())
}

#[tokio::test]
async fn a_store_knows_its_file_and_a_checkpoint_folds_the_log_back_into_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mail.db");
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.path(), path);

    add_account(&store, "a").await.unwrap();
    assert!(
        log_size(&store) > 0,
        "a commit is in the log until a checkpoint folds it back"
    );
    // Nothing holds a snapshot, so the log is all folded back, and emptied.
    store.checkpoint(Checkpoint::Passive).await.unwrap();
    store.checkpoint(Checkpoint::Truncate).await.unwrap();
    assert_eq!(log_size(&store), 0);
    // What was folded back is in the file, and a store opened on it reads it.
    drop(store);
    let reopened = Store::open(&path).await.unwrap();
    assert_eq!(accounts(&mut reopened.read().await.unwrap()).await, 1);

    // A checkpoint waits for a write that is open, and a snapshot that is open does not stop one.
    let mut snapshot = reopened.read().await.unwrap();
    assert_eq!(accounts(&mut snapshot).await, 1);
    add_account(&reopened, "b").await.unwrap();
    reopened.checkpoint(Checkpoint::Passive).await.unwrap();
    assert_eq!(accounts(&mut snapshot).await, 1);
}

#[tokio::test]
async fn every_text_value_is_in_the_text_a_test_searches() {
    let (_dir, store) = testing::open().await;
    let ada = testing::id("ada");
    testing::add(&store, &ada, "ada.lovelace@example.test").await;
    let text = testing::all_text(&store).await;
    assert!(text.contains("ada.lovelace@example.test"), "{text}");
    assert!(!text.contains("hunter2"));
}

/// Another process is a second store on the same file: its commit is heard here as anything at
/// all, and this store's own commit is told once, as what it touched, not again as another's.
#[tokio::test]
async fn another_process_committing_is_heard_and_this_ones_own_commit_is_not_heard_twice() {
    let (folder, here) = open().await;
    let elsewhere = Store::open(&folder.path().join("mail.db")).await.unwrap();
    let _hearing = here.hear_others().await;
    let mut told = here.subscribe();

    add_account(&elsewhere, "ada").await.unwrap();
    let heard = tokio::time::timeout(std::time::Duration::from_secs(20), told.recv())
        .await
        .expect("another process's commit was never heard")
        .unwrap();
    assert_eq!(heard, crate::Topics::everything());

    add_account(&here, "bea").await.unwrap();
    let own = told.recv().await.unwrap();
    assert!(own.accounts.contains(&AccountId::parse("bea").unwrap()));
    assert_ne!(own, crate::Topics::everything());
    // A look at the file after this store's own commit finds nothing moved.
    let again = tokio::time::timeout(std::time::Duration::from_millis(500), told.recv()).await;
    assert!(
        again.is_err(),
        "this store's own commit was heard as another's: {again:?}"
    );
}

/// Two who ask to hear other processes share one looking, so another's commit is told once.
#[tokio::test]
async fn hearing_asked_twice_is_one_looking_and_another_commit_is_told_once() {
    let (folder, here) = open().await;
    let elsewhere = Store::open(&folder.path().join("mail.db")).await.unwrap();
    let first = here.hear_others().await;
    let second = here.hear_others().await;
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    let mut told = here.subscribe();
    add_account(&elsewhere, "ada").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(20), told.recv())
        .await
        .expect("another process's commit was never heard")
        .unwrap();
    let again = tokio::time::timeout(std::time::Duration::from_millis(500), told.recv()).await;
    assert!(again.is_err(), "told twice: {again:?}");
}

/// An account this build cannot read is left out of the list, and the others are still listed;
/// asked for by its id, it says why.
#[tokio::test]
async fn an_unreadable_account_is_left_out_of_the_list_and_says_why_when_asked_for() {
    let (_dir, store) = open().await;
    let ada = testing::id("ada");
    let odd = testing::id("odd");
    testing::add(&store, &ada, "ada@example.test").await;
    testing::unreadable_account(&store, &odd).await;
    let mut read = store.read().await.unwrap();
    let listed: Vec<AccountId> = crate::account::list(&mut read)
        .await
        .unwrap()
        .into_iter()
        .map(|account| account.id)
        .collect();
    assert_eq!(listed, [ada]);
    assert!(matches!(
        crate::account::get(&mut read, &odd).await,
        Err(StoreError::Unreadable { .. })
    ));
}

/// The upgrade marks what an older reading got wrong, and nothing else: letters lost in a name, a
/// subject or the text, and a whole message with no words, or so few that they may only stand in for
/// its HTML. One held by its headers has no bytes to
/// read again.
#[tokio::test]
async fn mail_an_older_reading_got_wrong_is_marked_to_be_read_again() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mail.db");
    let ada = testing::id("ada");
    let store = Store::open(&path).await.unwrap();
    testing::add(&store, &ada, "ada@example.test").await;
    let raw = testing::put_blob(&store, b"bytes").await;
    let words = "words ".repeat(100);
    let whole = |n: u32, text: Option<&str>| {
        let mut record = testing::record(&ada, ThreadId::generate(), n);
        record.body = crate::message::Body::Whole {
            raw,
            text: text.map(str::to_owned),
        };
        record
    };
    let fine = whole(1, Some(&words));
    let wordless = whole(2, None);
    let blank = whole(3, Some(" \r\n"));
    let stub = whole(9, Some("EDM HTML"));
    let lost = whole(4, Some("caf\u{fffd}"));
    let mut sender = whole(5, Some(&words));
    sender.from.as_mut().unwrap().name = Some("momo\u{fffd}".to_owned());
    let mut written_to = whole(6, Some(&words));
    written_to.to[0].name = Some("momo\u{fffd}".to_owned());
    let mut subject = whole(7, Some(&words));
    subject.subject = "\u{fffd}".to_owned();
    let headers = testing::record(&ada, ThreadId::generate(), 8);
    let wrong = [
        &wordless,
        &blank,
        &stub,
        &lost,
        &sender,
        &written_to,
        &subject,
    ];
    let mut expected: Vec<_> = wrong.iter().map(|record| record.id).collect();
    expected.sort_unstable();
    let all: Vec<_> = wrong
        .into_iter()
        .chain([&fine, &headers])
        .cloned()
        .collect();
    testing::put(&store, &all).await;
    let mut write = store.write().await.unwrap();
    as_version_21_left_it(&mut write).await;
    sqlx::raw_sql(
        "DROP INDEX message_reread; ALTER TABLE message DROP COLUMN reread; \
         PRAGMA user_version = 19",
    )
    .execute(write.connection())
    .await
    .unwrap();
    write.commit().await.unwrap();
    drop(store);

    let store = Store::open(&path).await.unwrap();
    let mut read = store.read().await.unwrap();
    let mut marked = crate::message::to_reread(&mut read, None, 100)
        .await
        .unwrap();
    marked.sort_unstable();
    assert_eq!(marked, expected);
}
