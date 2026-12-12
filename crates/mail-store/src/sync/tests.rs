use mail_domain::{AccountId, MailboxRef, SyncCursor};
use sqlx::Row;

use super::*;
use crate::fixture::{self, at, committed, id, open};
use crate::transaction::sealed::Sealed;
use crate::{Store, StoreError};

async fn ada() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    fixture::folders(&store, &ada, &["INBOX", "Sent"]).await;
    (dir, store, ada)
}

fn mailbox(account: &AccountId, path: &str) -> MailboxRef {
    MailboxRef {
        account: account.clone(),
        path: path.to_owned(),
    }
}

fn imap(uidnext: u32) -> SyncCursor {
    SyncCursor::Imap {
        uidvalidity: 7,
        uidnext,
        modseq: Some(11),
    }
}

async fn rows(store: &Store) -> i64 {
    let mut read = store.read().await.unwrap();
    sqlx::query("SELECT count(*) AS n FROM sync_state")
        .fetch_one(read.connection())
        .await
        .unwrap()
        .get("n")
}

#[tokio::test]
async fn a_cursor_reads_back_whole_per_folder_and_with_its_time() {
    let (_dir, store, ada) = ada().await;
    let (inbox, sent) = (mailbox(&ada, "INBOX"), mailbox(&ada, "Sent"));
    {
        let mut read = store.read().await.unwrap();
        assert_eq!(cursor(&mut read, &inbox).await.unwrap(), None);
        assert_eq!(state(&mut read, &inbox).await.unwrap(), None);
    }
    let (_, topics) = committed!(store, w => {
        put_cursor(&mut w, &inbox, &imap(10), at(1_000)).await.unwrap();
        put_cursor(&mut w, &sent, &SyncCursor::Graph { delta_link: "https://delta".to_owned() }, at(2_000)).await.unwrap();
    });
    assert!(topics.accounts.contains(&ada));

    let mut read = store.read().await.unwrap();
    assert_eq!(cursor(&mut read, &inbox).await.unwrap(), Some(imap(10)));
    assert_eq!(
        cursor(&mut read, &sent).await.unwrap(),
        Some(SyncCursor::Graph {
            delta_link: "https://delta".to_owned()
        })
    );
    assert_eq!(
        state(&mut read, &inbox).await.unwrap(),
        Some(State {
            cursor: imap(10),
            held_through: None,
            synced_at: at(1_000),
            swept: Swept::default(),
        })
    );
    assert_eq!(last_synced(&mut read, &ada).await.unwrap(), Some(at(2_000)));
    assert_eq!(last_synced(&mut read, &id("nobody")).await.unwrap(), None);
}

#[tokio::test]
async fn the_cursor_of_a_whole_account_is_kept_under_the_jmap_mailbox() {
    let (_dir, store, ada) = ada().await;
    let all = mailbox(&ada, mail_domain::JMAP_ALL);
    let jmap = SyncCursor::Jmap {
        email_state: "e1".to_owned(),
        mailbox_state: "m1".to_owned(),
    };
    committed!(store, w => {
        put_cursor(&mut w, &all, &jmap, at(5)).await.unwrap();
        put_cursor(&mut w, &mailbox(&ada, "INBOX"), &imap(1), at(5)).await.unwrap();
    });
    let moved = SyncCursor::Jmap {
        email_state: "e2".to_owned(),
        mailbox_state: "m1".to_owned(),
    };
    committed!(store, w => {
        put_cursor(&mut w, &all, &moved, at(6)).await.unwrap();
        mark_flags_swept(&mut w, &all, at(7)).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(cursor(&mut read, &all).await.unwrap(), Some(moved));
    assert_eq!(swept(&mut read, &all).await.unwrap().flags, Some(at(7)));
    assert_eq!(
        cursor(&mut read, &mailbox(&ada, "INBOX")).await.unwrap(),
        Some(imap(1))
    );
    drop(read);
    assert_eq!(
        rows(&store).await,
        2,
        "one row for the account, one for the folder"
    );

    committed!(store, w => forget(&mut w, &all).await.unwrap());
    assert_eq!(rows(&store).await, 1);
}

#[tokio::test]
async fn a_cursor_for_a_folder_that_is_not_stored_is_refused() {
    let (_dir, store, ada) = ada().await;
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        put_cursor(&mut write, &mailbox(&ada, "Nowhere"), &imap(1), at(1)).await,
        Err(StoreError::NotFound { what: "folder" })
    ));
}

#[tokio::test]
async fn a_cursor_that_has_not_moved_is_left_alone_for_a_minute() {
    let (_dir, store, ada) = ada().await;
    let inbox = mailbox(&ada, "INBOX");
    let (_, first) =
        committed!(store, w => put_cursor(&mut w, &inbox, &imap(10), at(1_000_000)).await.unwrap());
    assert!(!first.is_empty());

    // Half a minute on, by the caller's clock: nothing is written, and nothing is said.
    let (_, later) =
        committed!(store, w => put_cursor(&mut w, &inbox, &imap(10), at(1_030_000)).await.unwrap());
    assert!(later.is_empty());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        last_synced(&mut read, &ada).await.unwrap(),
        Some(at(1_000_000))
    );
    drop(read);

    // A cursor that moved is written at once.
    let (_, moved) =
        committed!(store, w => put_cursor(&mut w, &inbox, &imap(11), at(1_031_000)).await.unwrap());
    assert!(!moved.is_empty());
    // Past the minute it says the pass ran, still as one row for the folder.
    let (_, stale) =
        committed!(store, w => put_cursor(&mut w, &inbox, &imap(11), at(1_092_000)).await.unwrap());
    assert!(!stale.is_empty());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        last_synced(&mut read, &ada).await.unwrap(),
        Some(at(1_092_000))
    );
    drop(read);
    assert_eq!(rows(&store).await, 1);
}

#[tokio::test]
async fn a_folder_never_swept_has_no_times_and_a_mark_reads_back_and_survives_a_cursor() {
    let (_dir, store, ada) = ada().await;
    let (inbox, sent) = (mailbox(&ada, "INBOX"), mailbox(&ada, "Sent"));
    committed!(store, w => {
        put_cursor(&mut w, &inbox, &imap(1), at(1)).await.unwrap();
        put_cursor(&mut w, &sent, &imap(1), at(1)).await.unwrap();
    });
    {
        let mut read = store.read().await.unwrap();
        assert_eq!(swept(&mut read, &inbox).await.unwrap(), Swept::default());
    }
    committed!(store, w => mark_flags_swept(&mut w, &inbox, at(10)).await.unwrap());
    {
        let mut read = store.read().await.unwrap();
        assert_eq!(
            swept(&mut read, &inbox).await.unwrap(),
            Swept {
                flags: Some(at(10)),
                expunges: None
            }
        );
    }
    committed!(store, w => mark_expunges_swept(&mut w, &inbox, at(20)).await.unwrap());
    // Another folder is its own schedule, and a later cursor takes none of it back.
    committed!(store, w => put_cursor(&mut w, &inbox, &imap(2), at(30)).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        swept(&mut read, &inbox).await.unwrap(),
        Swept {
            flags: Some(at(10)),
            expunges: Some(at(20))
        }
    );
    assert_eq!(swept(&mut read, &sent).await.unwrap(), Swept::default());
}

#[tokio::test]
async fn a_folder_with_no_cursor_yet_holds_no_marks() {
    let (_dir, store, ada) = ada().await;
    let inbox = mailbox(&ada, "INBOX");
    let (_, topics) = committed!(store, w => {
        mark_flags_swept(&mut w, &inbox, at(10)).await.unwrap();
        mark_held_through(&mut w, &inbox, &imap(3)).await.unwrap();
        mark_expunges_swept(&mut w, &mailbox(&ada, "Nowhere"), at(10)).await.unwrap();
    });
    assert!(topics.is_empty());
    let mut read = store.read().await.unwrap();
    assert_eq!(swept(&mut read, &inbox).await.unwrap(), Swept::default());
    assert_eq!(held_through(&mut read, &inbox).await.unwrap(), None);
}

#[tokio::test]
async fn held_through_reads_back_and_goes_with_the_folders_cursor() {
    let (_dir, store, ada) = ada().await;
    let inbox = mailbox(&ada, "INBOX");
    committed!(store, w => put_cursor(&mut w, &inbox, &imap(1), at(1)).await.unwrap());
    committed!(store, w => mark_held_through(&mut w, &inbox, &imap(9)).await.unwrap());
    committed!(store, w => put_cursor(&mut w, &inbox, &imap(12), at(2)).await.unwrap());
    {
        let mut read = store.read().await.unwrap();
        assert_eq!(
            held_through(&mut read, &inbox).await.unwrap(),
            Some(imap(9))
        );
        assert_eq!(cursor(&mut read, &inbox).await.unwrap(), Some(imap(12)));
    }
    committed!(store, w => forget(&mut w, &inbox).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(held_through(&mut read, &inbox).await.unwrap(), None);
    assert_eq!(cursor(&mut read, &inbox).await.unwrap(), None);
}

#[tokio::test]
async fn removing_a_folder_removes_its_cursor() {
    let (_dir, store, ada) = ada().await;
    committed!(store, w => put_cursor(&mut w, &mailbox(&ada, "Sent"), &imap(1), at(1)).await.unwrap());
    committed!(store, w => crate::folder::remove(&mut w, &ada, "Sent").await.unwrap());
    assert_eq!(rows(&store).await, 0);
}
