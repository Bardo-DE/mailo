use mail_domain::{AccountId, MailboxRef, MailboxRole, MessageId, Placing, RemoteRef, SyncCursor};
use mail_logic::dispatch::{Answered, Place, SYNCS_TO_FIND, Unplaced};
use sqlx::Row;

use super::*;
use crate::Store;
use crate::fixture::{self, at, committed, id, open};
use crate::transaction::sealed::Sealed;

async fn ada() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    fixture::folders(&store, &ada, &["INBOX", "Archive", "Trash"]).await;
    (dir, store, ada)
}

fn imap(path: &str, uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: path.to_owned(),
        uidvalidity: 7,
        uid,
    }
}

fn graph(path: &str, id: &str) -> RemoteRef {
    RemoteRef::Graph {
        mailbox: path.to_owned(),
        id: id.to_owned(),
    }
}

fn pop(uidl: &str) -> RemoteRef {
    RemoteRef::Pop {
        uidl: uidl.to_owned(),
    }
}

fn jmap(email_id: &str) -> RemoteRef {
    RemoteRef::Jmap {
        email_id: email_id.into(),
    }
}

fn mailbox(account: &AccountId, path: &str) -> MailboxRef {
    MailboxRef {
        account: account.clone(),
        path: path.to_owned(),
    }
}

/// A message of `account` in a thread of its own, headers only.
async fn message(store: &Store, account: &AccountId) -> MessageId {
    let thread = fixture::bare_thread(store, account).await;
    fixture::bare_message(store, account, thread).await
}

async fn map(store: &Store, account: &AccountId, remote: &RemoteRef, message: MessageId) {
    committed!(store, w => put(&mut w, account, remote, message).await.unwrap());
}

async fn addresses(store: &Store, message: MessageId) -> Vec<RemoteRef> {
    let mut read = store.read().await.unwrap();
    addresses_of(&mut read, message).await.unwrap()
}

async fn held(store: &Store, account: &AccountId, path: &str) -> Vec<RemoteRef> {
    let mut read = store.read().await.unwrap();
    held_in(&mut read, &mailbox(account, path)).await.unwrap()
}

async fn owner(store: &Store, account: &AccountId, remote: &RemoteRef) -> Option<MessageId> {
    let mut read = store.read().await.unwrap();
    message_of(&mut read, account, remote).await.unwrap()
}

async fn rows(store: &Store, table: &str) -> i64 {
    let mut read = store.read().await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) AS n FROM {table}"
    )))
    .fetch_one(read.connection())
    .await
    .unwrap()
    .get("n")
}

#[tokio::test]
async fn an_address_of_every_protocol_maps_to_its_message_and_reads_back_as_itself() {
    let (_dir, store, ada) = ada().await;
    let every = [
        imap("INBOX", 4),
        pop("UIDL-1"),
        graph("Archive", "AAMk/a+b=="),
        jmap("Mf40b5f831"),
    ];
    for remote in &every {
        let one = message(&store, &ada).await;
        let (_, topics) = committed!(store, w => put(&mut w, &ada, remote, one).await.unwrap());
        assert!(topics.accounts.contains(&ada));

        assert_eq!(owner(&store, &ada, remote).await, Some(one));
        assert_eq!(addresses(&store, one).await, vec![remote.clone()]);
        let mut read = store.read().await.unwrap();
        assert_eq!(
            at_row(&mut read, &ada, remote).await,
            Address {
                message: Some(one),
                thread_id: None,
                deleting: None,
                tombstone: false
            }
        );
        assert!(is_addressed(&mut read, one).await.unwrap());
    }
    // None of them is another's: a POP3 UIDL is not the JMAP id of the same text.
    let mut read = store.read().await.unwrap();
    assert_eq!(
        message_of(&mut read, &ada, &jmap("UIDL-1")).await.unwrap(),
        None
    );
    assert_eq!(
        message_of(&mut read, &ada, &imap("INBOX", 5))
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        message_of(&mut read, &ada, &imap("Nowhere", 4))
            .await
            .unwrap(),
        None,
        "a folder that is not stored holds nothing"
    );
}

async fn at_row(read: &mut crate::Read, account: &AccountId, remote: &RemoteRef) -> Address {
    get(read, account, remote).await.unwrap().unwrap()
}

#[tokio::test]
async fn a_message_has_many_addresses_and_forgetting_one_leaves_the_rest() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &imap("Archive", 9), one).await;
    map(&store, &ada, &graph("INBOX", "g1"), one).await;
    assert_eq!(
        addresses(&store, one).await,
        vec![imap("Archive", 9), imap("INBOX", 1), graph("INBOX", "g1")]
    );

    let (gone, _) = committed!(store, w => forget(&mut w, &ada, &imap("INBOX", 1)).await.unwrap());
    assert_eq!(gone, Some(one));
    assert_eq!(
        addresses(&store, one).await,
        vec![imap("Archive", 9), graph("INBOX", "g1")]
    );
    let (again, _) = committed!(store, w => forget(&mut w, &ada, &imap("INBOX", 1)).await.unwrap());
    assert_eq!(again, None, "forgetting what is not held says so");

    let (_, _) = committed!(store, w => {
        forget(&mut w, &ada, &imap("Archive", 9)).await.unwrap();
        forget(&mut w, &ada, &graph("INBOX", "g1")).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert!(!is_addressed(&mut read, one).await.unwrap());
}

#[tokio::test]
async fn an_address_is_written_to_a_folder_that_is_stored_and_to_no_other() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    let mut write = store.write().await.unwrap();
    for remote in [imap("Nowhere", 1), graph("Nowhere", "g")] {
        assert!(matches!(
            put(&mut write, &ada, &remote, one).await,
            Err(StoreError::NotFound { what: "folder" })
        ));
    }
    // The other accounts' folders are not this one's.
    drop(write);
    fixture::add(&store, &id("bob"), "bob@example.test").await;
    fixture::folders(&store, &id("bob"), &["Bobs"]).await;
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        put(&mut write, &ada, &imap("Bobs", 1), one).await,
        Err(StoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn the_same_uidl_on_two_accounts_is_two_addresses() {
    let (_dir, store, ada) = ada().await;
    let bob = id("bob");
    fixture::add(&store, &bob, "bob@example.test").await;
    let (hers, his) = (message(&store, &ada).await, message(&store, &bob).await);
    map(&store, &ada, &pop("same"), hers).await;
    map(&store, &bob, &pop("same"), his).await;
    assert_eq!(owner(&store, &ada, &pop("same")).await, Some(hers));
    assert_eq!(owner(&store, &bob, &pop("same")).await, Some(his));
    let mut read = store.read().await.unwrap();
    assert_eq!(
        held_at(&mut read, &ada, &[pop("same"), pop("other")])
            .await
            .unwrap(),
        vec![(pop("same"), hers)]
    );
}

#[tokio::test]
async fn mapping_an_address_again_moves_it_to_the_new_message() {
    let (_dir, store, ada) = ada().await;
    let (one, two) = (message(&store, &ada).await, message(&store, &ada).await);
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &imap("INBOX", 1), two).await;
    assert_eq!(owner(&store, &ada, &imap("INBOX", 1)).await, Some(two));
    assert_eq!(addresses(&store, one).await, Vec::<RemoteRef>::new());
    assert_eq!(rows(&store, "remote_imap").await, 1);
}

#[tokio::test]
async fn a_thread_id_is_held_before_its_message_and_goes_with_the_address() {
    let (_dir, store, ada) = ada().await;
    let remote = imap("INBOX", 3);
    let (_, topics) = committed!(store, w => {
        hold_thread_id(&mut w, &ada, &remote, "1234").await.unwrap();
        // Only IMAP says anything of one.
        hold_thread_id(&mut w, &ada, &pop("p"), "9").await.unwrap();
    });
    assert!(topics.accounts.contains(&ada));
    {
        let mut read = store.read().await.unwrap();
        assert_eq!(
            get(&mut read, &ada, &remote).await.unwrap(),
            Some(Address {
                message: None,
                thread_id: Some("1234".to_owned()),
                deleting: None,
                tombstone: false
            })
        );
        assert_eq!(
            thread_id_of(&mut read, &ada, &remote).await.unwrap(),
            Some("1234".to_owned())
        );
        assert_eq!(get(&mut read, &ada, &pop("p")).await.unwrap(), None);
        assert_eq!(
            held_at(&mut read, &ada, std::slice::from_ref(&remote))
                .await
                .unwrap(),
            vec![]
        );
    }
    // Its message arrives: the thread id stays.
    let one = message(&store, &ada).await;
    map(&store, &ada, &remote, one).await;
    let mut read = store.read().await.unwrap();
    assert_eq!(
        thread_id_of(&mut read, &ada, &remote).await.unwrap(),
        Some("1234".to_owned())
    );
    drop(read);

    committed!(store, w => forget(&mut w, &ada, &remote).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(thread_id_of(&mut read, &ada, &remote).await.unwrap(), None);
}

#[tokio::test]
async fn a_move_remaps_the_message_to_its_new_address_with_its_thread_id() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    let (from, to) = (graph("INBOX", "old"), graph("Archive", "new"));
    map(&store, &ada, &from, one).await;
    let (moved, _) = committed!(store, w => remap(&mut w, &ada, &from, &to).await.unwrap());
    assert!(moved);
    assert_eq!(addresses(&store, one).await, vec![to.clone()]);
    assert_eq!(owner(&store, &ada, &from).await, None);

    // IMAP: the thread id goes with it.
    let (from, to) = (imap("INBOX", 1), imap("Archive", 5));
    map(&store, &ada, &from, one).await;
    committed!(store, w => hold_thread_id(&mut w, &ada, &from, "77").await.unwrap());
    committed!(store, w => remap(&mut w, &ada, &from, &to).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        thread_id_of(&mut read, &ada, &to).await.unwrap(),
        Some("77".to_owned())
    );
    assert_eq!(get(&mut read, &ada, &from).await.unwrap(), None);
}

#[tokio::test]
async fn a_remap_onto_an_address_a_sync_already_mapped_leaves_one_row() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    let (from, to) = (graph("INBOX", "old"), graph("Archive", "new"));
    map(&store, &ada, &from, one).await;
    map(&store, &ada, &to, one).await;
    committed!(store, w => remap(&mut w, &ada, &from, &to).await.unwrap());
    assert_eq!(addresses(&store, one).await, vec![to]);
    assert_eq!(rows(&store, "remote_graph").await, 1);
}

#[tokio::test]
async fn remapping_what_nobody_holds_does_nothing_and_across_protocols_is_refused() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    let (moved, topics) = committed!(store, w => remap(
        &mut w, &ada, &graph("INBOX", "ghost"), &graph("Archive", "new")
    ).await.unwrap());
    assert!(!moved);
    assert!(topics.is_empty());
    assert_eq!(rows(&store, "remote_graph").await, 0);

    map(&store, &ada, &pop("p"), one).await;
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        remap(&mut write, &ada, &pop("p"), &jmap("j")).await,
        Err(StoreError::Conflict { .. })
    ));
}

#[tokio::test]
async fn a_copy_maps_the_new_address_unless_it_is_mapped_already() {
    let (_dir, store, ada) = ada().await;
    let (one, two) = (message(&store, &ada).await, message(&store, &ada).await);
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &imap("Archive", 2), two).await;
    committed!(store, w => {
        copied(&mut w, &ada, &imap("INBOX", 1), &imap("Trash", 8)).await.unwrap();
        // Mapped already, to another message: left as it is.
        copied(&mut w, &ada, &imap("INBOX", 1), &imap("Archive", 2)).await.unwrap();
        // Nothing to copy.
        copied(&mut w, &ada, &imap("INBOX", 99), &imap("Trash", 9)).await.unwrap();
    });
    assert_eq!(owner(&store, &ada, &imap("Trash", 8)).await, Some(one));
    assert_eq!(owner(&store, &ada, &imap("Archive", 2)).await, Some(two));
    assert_eq!(owner(&store, &ada, &imap("Trash", 9)).await, None);
}

#[tokio::test]
async fn letting_go_of_a_copy_leaves_its_message_here_at_no_address() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    map(&store, &ada, &pop("p1"), one).await;
    committed!(store, w => let_go_of(&mut w, &ada, &[pop("p1"), pop("never")]).await.unwrap());
    assert_eq!(addresses(&store, one).await, vec![]);
    let mut read = store.read().await.unwrap();
    assert!(
        crate::message::thread_of(&mut read, one)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_message_moved_to_no_known_address_waits_to_be_found_and_is_given_up() {
    let (_dir, store, ada) = ada().await;
    let (one, kept) = (message(&store, &ada).await, message(&store, &ada).await);
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &imap("INBOX", 2), kept).await;
    map(&store, &ada, &imap("Archive", 2), kept).await;
    committed!(store, w => {
        unmap(&mut w, &ada, &imap("INBOX", 1), Some("Archive")).await.unwrap();
        // Another address remains: it is not lost.
        unmap(&mut w, &ada, &imap("INBOX", 2), Some("Archive")).await.unwrap();
        // Nothing held there.
        unmap(&mut w, &ada, &imap("INBOX", 3), None).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(addresses_of(&mut read, one).await.unwrap(), vec![]);
    assert_eq!(
        unplaced::of(&mut read, one).await.unwrap(),
        Some(Unplaced {
            mailbox: Some("Archive".to_owned()),
            syncs: 0,
            passes: 0
        })
    );
    assert!(!unplaced::is(&mut read, kept).await.unwrap());
    assert_eq!(
        unplaced::into(&mut read, one).await.unwrap(),
        Some("Archive".to_owned())
    );
    assert_eq!(
        place_of(&mut read, one).await.unwrap(),
        Place::Unplaced(Unplaced {
            mailbox: Some("Archive".to_owned()),
            syncs: 0,
            passes: 0
        })
    );
    assert_eq!(
        place_of(&mut read, kept).await.unwrap(),
        Place::At(vec![imap("Archive", 2)])
    );
    assert_eq!(
        place_of(&mut read, MessageId::generate()).await.unwrap(),
        Place::Gone
    );
    drop(read);

    // A pass that synced Archive in full and did not find it counts as a sync that missed it; one
    // that did not look counts as a pass.
    for synced in ["Archive", "Archive", "Sent"] {
        let synced = vec![synced.to_owned()];
        committed!(store, w => unplaced::pass(&mut w, &ada, &synced).await.unwrap());
    }
    let mut read = store.read().await.unwrap();
    let waiting = unplaced::of(&mut read, one).await.unwrap().unwrap();
    assert_eq!((waiting.syncs, waiting.passes), (2, 1));
    assert_eq!(waiting.given_up(), None);
    drop(read);
    committed!(store, w => unplaced::pass(&mut w, &ada, &["Archive".to_owned()]).await.unwrap());
    let mut read = store.read().await.unwrap();
    let waiting = unplaced::of(&mut read, one).await.unwrap().unwrap();
    assert_eq!(waiting.syncs, SYNCS_TO_FIND);
    assert!(waiting.given_up().is_some());
    drop(read);

    // The sync that finds it ends the wait.
    map(&store, &ada, &imap("Archive", 6), one).await;
    let mut read = store.read().await.unwrap();
    assert!(!unplaced::is(&mut read, one).await.unwrap());
}

#[tokio::test]
async fn a_pass_of_one_account_counts_against_its_own_messages_only() {
    let (_dir, store, ada) = ada().await;
    let bob = id("bob");
    fixture::add(&store, &bob, "bob@example.test").await;
    let (hers, his) = (message(&store, &ada).await, message(&store, &bob).await);
    map(&store, &ada, &pop("a"), hers).await;
    map(&store, &bob, &pop("b"), his).await;
    committed!(store, w => {
        unmap(&mut w, &ada, &pop("a"), None).await.unwrap();
        unmap(&mut w, &bob, &pop("b"), None).await.unwrap();
        unplaced::pass(&mut w, &ada, &[]).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(
        unplaced::of(&mut read, hers).await.unwrap().unwrap().passes,
        1
    );
    assert_eq!(
        unplaced::of(&mut read, his).await.unwrap().unwrap().passes,
        0
    );
}

#[tokio::test]
async fn a_uidvalidity_reset_drops_the_folders_addresses_and_keeps_the_messages() {
    let (_dir, store, ada) = ada().await;
    let (one, two) = (message(&store, &ada).await, message(&store, &ada).await);
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &imap("Archive", 1), two).await;
    committed!(store, w => hold_thread_id(&mut w, &ada, &imap("INBOX", 4), "5").await.unwrap());
    let outbox = fixture::bare_outbox(&store, &ada).await;
    let third = message(&store, &ada).await;
    map(&store, &ada, &imap("INBOX", 8), third).await;
    committed!(store, w => {
        tombstone(&mut w, &ada, &[third], outbox).await.unwrap();
        reset_folder(&mut w, &ada, "INBOX").await.unwrap();
    });
    assert_eq!(held(&store, &ada, "INBOX").await, vec![]);
    assert_eq!(
        held(&store, &ada, "Archive").await,
        vec![imap("Archive", 1)]
    );
    let mut read = store.read().await.unwrap();
    assert_eq!(
        rows_in(&mut read, "remote_imap").await,
        1,
        "thread ids and tombstones went too"
    );
    assert!(
        crate::message::thread_of(&mut read, one)
            .await
            .unwrap()
            .is_some()
    );
}

async fn rows_in(read: &mut crate::Read, table: &str) -> i64 {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) AS n FROM {table}"
    )))
    .fetch_one(read.connection())
    .await
    .unwrap()
    .get("n")
}

#[tokio::test]
async fn a_deleted_message_leaves_a_tombstone_until_the_server_drops_it() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    let keep = message(&store, &ada).await;
    map(&store, &ada, &imap("Trash", 10), one).await;
    map(&store, &ada, &imap("Trash", 11), keep).await;
    let outbox = fixture::bare_outbox(&store, &ada).await;
    assert_eq!(
        held(&store, &ada, "Trash").await,
        vec![imap("Trash", 10), imap("Trash", 11)]
    );

    committed!(store, w => {
        delete_messages(&mut w, &ada, &[one], Some(outbox)).await.unwrap();
    });
    // Gone here at once, and still counted as held there, so a sync does not fetch it back.
    {
        let mut read = store.read().await.unwrap();
        assert_eq!(
            crate::message::thread_of(&mut read, one).await.unwrap(),
            None
        );
        assert_eq!(
            held_in(&mut read, &mailbox(&ada, "Trash")).await.unwrap(),
            vec![imap("Trash", 10), imap("Trash", 11)]
        );
        assert_eq!(
            destroyed_by(&mut read, outbox).await.unwrap(),
            vec![imap("Trash", 10)]
        );
        assert_eq!(
            get(&mut read, &ada, &imap("Trash", 10)).await.unwrap(),
            Some(Address {
                message: None,
                thread_id: None,
                deleting: Some(outbox),
                tombstone: true
            })
        );
        assert_eq!(
            message_of(&mut read, &ada, &imap("Trash", 10))
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            copies_deleted_here(&mut read, &mailbox(&ada, "Trash"), 10)
                .await
                .unwrap(),
            vec![imap("Trash", 10)]
        );
        assert_eq!(place_of(&mut read, one).await.unwrap(), Place::Gone);
    }

    // The server answers: the tombstone stays, no longer waiting, until a sync no longer lists it.
    committed!(store, w => settle(&mut w, &ada, outbox, Answered::Done).await.unwrap());
    {
        let mut read = store.read().await.unwrap();
        assert_eq!(destroyed_by(&mut read, outbox).await.unwrap(), vec![]);
        assert_eq!(
            get(&mut read, &ada, &imap("Trash", 10))
                .await
                .unwrap()
                .unwrap()
                .deleting,
            None
        );
    }
    assert_eq!(
        held(&store, &ada, "Trash").await,
        vec![imap("Trash", 10), imap("Trash", 11)]
    );
    committed!(store, w => forget(&mut w, &ada, &imap("Trash", 10)).await.unwrap());
    assert_eq!(held(&store, &ada, "Trash").await, vec![imap("Trash", 11)]);
}

#[tokio::test]
async fn a_refused_deletion_lets_the_next_sync_bring_the_message_back() {
    let (_dir, store, ada) = ada().await;
    let (one, other) = (message(&store, &ada).await, message(&store, &ada).await);
    map(&store, &ada, &imap("Trash", 10), one).await;
    map(&store, &ada, &pop("p"), other).await;
    let (first, second) = (
        fixture::bare_outbox(&store, &ada).await,
        fixture::bare_outbox(&store, &ada).await,
    );
    committed!(store, w => {
        tombstone(&mut w, &ada, &[one], first).await.unwrap();
        tombstone(&mut w, &ada, &[other], second).await.unwrap();
        crate::message::delete(&mut w, &[one, other]).await.unwrap();
        settle(&mut w, &ada, first, Answered::Refused).await.unwrap();
    });
    assert_eq!(held(&store, &ada, "Trash").await, vec![]);
    // The other's deletion is still waiting.
    assert_eq!(held(&store, &ada, "INBOX").await, vec![pop("p")]);
    let mut read = store.read().await.unwrap();
    assert_eq!(
        destroyed_by(&mut read, second).await.unwrap(),
        vec![pop("p")]
    );
}

#[tokio::test]
async fn an_entry_removed_from_the_queue_leaves_its_tombstones_waiting_on_nothing() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    map(&store, &ada, &jmap("j1"), one).await;
    let outbox = fixture::bare_outbox(&store, &ada).await;
    committed!(store, w => tombstone(&mut w, &ada, &[one], outbox).await.unwrap());
    committed!(store, w => {
        sqlx::query("DELETE FROM outbox WHERE id = ?")
            .bind(outbox.as_i64())
            .execute(w.connection())
            .await
            .unwrap();
    });
    let mut read = store.read().await.unwrap();
    let kept = get(&mut read, &ada, &jmap("j1")).await.unwrap().unwrap();
    assert!(kept.tombstone);
    assert_eq!(kept.deleting, None);
    assert_eq!(
        held_in(&mut read, &mailbox(&ada, "*")).await.unwrap(),
        vec![jmap("j1")]
    );
}

#[tokio::test]
async fn forgetting_a_messages_addresses_before_deleting_it_leaves_no_row_behind() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &pop("p"), one).await;
    committed!(store, w => {
        delete_messages(&mut w, &ada, &[one], None).await.unwrap();
    });
    assert_eq!(rows(&store, "remote_imap").await, 0);
    assert_eq!(rows(&store, "remote_pop3").await, 0);
}

#[tokio::test]
async fn pop3_and_jmap_addresses_are_held_under_inbox_and_the_jmap_mailbox() {
    let (_dir, store, ada) = ada().await;
    let (one, two) = (message(&store, &ada).await, message(&store, &ada).await);
    map(&store, &ada, &pop("p"), one).await;
    map(&store, &ada, &jmap("j"), two).await;
    assert_eq!(held(&store, &ada, "INBOX").await, vec![pop("p")]);
    assert_eq!(held(&store, &ada, "*").await, vec![jmap("j")]);
    assert_eq!(held(&store, &ada, "Archive").await, vec![]);
    let mut read = store.read().await.unwrap();
    assert_eq!(
        messages_in(&mut read, &mailbox(&ada, "INBOX"))
            .await
            .unwrap(),
        vec![one]
    );
    assert_eq!(
        addresses_in(&mut read, &mailbox(&ada, "*"), &[one, two])
            .await
            .unwrap(),
        vec![(two, jmap("j"))]
    );
    assert_eq!(
        first_addresses(&mut read, &[one, two, MessageId::generate()])
            .await
            .unwrap(),
        vec![(one, pop("p")), (two, jmap("j"))]
    );
}

#[tokio::test]
async fn the_unfetched_and_the_old_copies_of_a_folder_are_found_by_their_addresses() {
    let (_dir, store, ada) = ada().await;
    let thread = fixture::bare_thread(&store, &ada).await;
    let headers = fixture::record(&ada, thread, 1);
    let newer = fixture::record(&ada, thread, 2);
    let mut whole = fixture::record(&ada, thread, 3);
    let mut trashed = fixture::record(&ada, thread, 4);
    for (record, hash) in [(&mut whole, 1), (&mut trashed, 2)] {
        record.body = crate::message::Body::Whole {
            raw: fixture::hash(hash),
            text: None,
        };
    }
    trashed.role = MailboxRole::Trash;
    fixture::put(
        &store,
        &[
            headers.clone(),
            newer.clone(),
            whole.clone(),
            trashed.clone(),
        ],
    )
    .await;
    for (record, uid) in [(&headers, 1), (&newer, 2), (&whole, 3), (&trashed, 4)] {
        map(&store, &ada, &imap("INBOX", uid), record.id).await;
    }
    // A message with the same address in another folder is not in this one.
    map(&store, &ada, &imap("Archive", 9), newer.id).await;

    let inbox = mailbox(&ada, "INBOX");
    let mut read = store.read().await.unwrap();
    // Headers only, newest first.
    assert_eq!(
        unfetched_in(&mut read, &inbox, None, 10).await.unwrap(),
        vec![imap("INBOX", 2), imap("INBOX", 1)]
    );
    assert_eq!(
        unfetched_in(&mut read, &inbox, Some(at(2_000)), 10)
            .await
            .unwrap(),
        vec![imap("INBOX", 2)]
    );
    assert_eq!(
        unfetched_in(&mut read, &inbox, None, 1).await.unwrap(),
        vec![imap("INBOX", 2)]
    );
    // Held in full and old enough (dated and stored before), oldest first.
    assert_eq!(
        copies_held_before(&mut read, &inbox, at(6_000_000), 10)
            .await
            .unwrap(),
        vec![imap("INBOX", 3), imap("INBOX", 4)]
    );
    assert_eq!(
        copies_held_before(&mut read, &inbox, at(6_000_000), 1)
            .await
            .unwrap(),
        vec![imap("INBOX", 3)]
    );
    // Stored at 5000s: a message dated long ago but stored lately is not old.
    assert_eq!(
        copies_held_before(&mut read, &inbox, at(4_500_000), 10)
            .await
            .unwrap(),
        vec![]
    );
    // In the Trash here, held in full: deleted here.
    assert_eq!(
        copies_deleted_here(&mut read, &inbox, 10).await.unwrap(),
        vec![imap("INBOX", 4)]
    );
}

#[tokio::test]
async fn a_header_only_message_in_the_trash_is_not_deleted_from_the_server() {
    let (_dir, store, ada) = ada().await;
    let thread = fixture::bare_thread(&store, &ada).await;
    let mut headers = fixture::record(&ada, thread, 1);
    headers.role = MailboxRole::Trash;
    fixture::put(&store, &[headers.clone()]).await;
    map(&store, &ada, &imap("Trash", 1), headers.id).await;
    let mut read = store.read().await.unwrap();
    assert_eq!(
        copies_deleted_here(&mut read, &mailbox(&ada, "Trash"), 10)
            .await
            .unwrap(),
        vec![]
    );
}

#[tokio::test]
async fn the_servers_size_of_a_message_is_read_through_its_address() {
    let (_dir, store, ada) = ada().await;
    let (one, two) = (message(&store, &ada).await, message(&store, &ada).await);
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &imap("INBOX", 2), two).await;
    committed!(store, w => crate::message::hold_server_sizes(&mut w, &[(one, 4_321)]).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        server_sizes_at(
            &mut read,
            &ada,
            &[imap("INBOX", 1), imap("INBOX", 2), imap("INBOX", 3)]
        )
        .await
        .unwrap(),
        vec![(imap("INBOX", 1), 4_321)]
    );
}

#[tokio::test]
async fn a_folder_rename_keeps_its_remote_rows() {
    let (_dir, store, ada) = ada().await;
    let (one, two, three, four) = (
        message(&store, &ada).await,
        message(&store, &ada).await,
        message(&store, &ada).await,
        message(&store, &ada).await,
    );
    map(&store, &ada, &imap("Archive", 1), one).await;
    map(&store, &ada, &imap("INBOX", 5), four).await;
    map(&store, &ada, &graph("Archive", "g"), two).await;
    let outbox = fixture::bare_outbox(&store, &ada).await;
    map(&store, &ada, &imap("Archive", 2), three).await;
    committed!(store, w => {
        tombstone(&mut w, &ada, &[three], outbox).await.unwrap();
        unmap(&mut w, &ada, &imap("INBOX", 5), Some("Archive")).await.unwrap();
        mark_one(&mut w, &ada, &imap("Archive", 7)).await;
        crate::sync::put_cursor(
            &mut w,
            &mailbox(&ada, "Archive"),
            &SyncCursor::Pop,
            at(10),
        ).await.unwrap();
    });
    committed!(store, w => folder::rename(&mut w, &ada, "Archive", "Old/Archive", Some('/')).await.unwrap());

    // Rows key on the folder's id, so every one is still there, now under the new path.
    assert_eq!(
        owner(&store, &ada, &imap("Old/Archive", 1)).await,
        Some(one)
    );
    assert_eq!(
        owner(&store, &ada, &graph("Old/Archive", "g")).await,
        Some(two)
    );
    assert_eq!(owner(&store, &ada, &imap("Archive", 1)).await, None);
    assert_eq!(held(&store, &ada, "Archive").await, vec![]);
    let mut read = store.read().await.unwrap();
    assert!(
        get(&mut read, &ada, &imap("Old/Archive", 2))
            .await
            .unwrap()
            .unwrap()
            .tombstone
    );
    assert_eq!(
        unreadable::since(&mut read, &mailbox(&ada, "Old/Archive"), at(0))
            .await
            .unwrap(),
        vec![imap("Old/Archive", 7)]
    );
    assert_eq!(
        crate::sync::cursor(&mut read, &mailbox(&ada, "Old/Archive"))
            .await
            .unwrap(),
        Some(SyncCursor::Pop)
    );
    assert_eq!(
        unplaced::into(&mut read, four).await.unwrap(),
        Some("Old/Archive".to_owned()),
        "a message waiting to be found in the folder waits in it still"
    );
}

async fn mark_one(write: &mut Write, account: &AccountId, remote: &RemoteRef) {
    unreadable::mark(write, account, std::slice::from_ref(remote), at(5))
        .await
        .unwrap();
}

#[tokio::test]
async fn unreadable_messages_are_kept_by_their_last_try() {
    let (_dir, store, ada) = ada().await;
    let inbox = mailbox(&ada, "INBOX");
    committed!(store, w => {
        unreadable::mark(&mut w, &ada, &[imap("INBOX", 1), imap("INBOX", 2), pop("p"), jmap("j"), graph("INBOX", "g")], at(100)).await.unwrap();
        unreadable::mark(&mut w, &ada, &[imap("Archive", 1)], at(100)).await.unwrap();
    });
    committed!(store, w => unreadable::mark(&mut w, &ada, &[imap("INBOX", 2)], at(300)).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        unreadable::since(&mut read, &inbox, at(0)).await.unwrap(),
        vec![
            imap("INBOX", 1),
            imap("INBOX", 2),
            pop("p"),
            graph("INBOX", "g")
        ]
    );
    assert_eq!(
        unreadable::since(&mut read, &inbox, at(200)).await.unwrap(),
        vec![imap("INBOX", 2)],
        "a later try replaces the earlier"
    );
    assert_eq!(
        unreadable::since(&mut read, &mailbox(&ada, "*"), at(0))
            .await
            .unwrap(),
        vec![jmap("j")]
    );
    drop(read);
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        unreadable::mark(&mut write, &ada, &[imap("Nowhere", 1)], at(1)).await,
        Err(StoreError::NotFound { what: "folder" })
    ));
}

#[tokio::test]
async fn a_folder_the_server_dropped_takes_its_addresses_cursor_and_unreadable_and_names_the_orphans()
 {
    let (_dir, store, ada) = ada().await;
    let (alone, shared) = (message(&store, &ada).await, message(&store, &ada).await);
    map(&store, &ada, &imap("Archive", 1), alone).await;
    map(&store, &ada, &imap("Archive", 2), shared).await;
    map(&store, &ada, &imap("INBOX", 2), shared).await;
    let mailbox_ = mailbox(&ada, "Archive");
    committed!(store, w => {
        unreadable::mark(&mut w, &ada, &[imap("Archive", 3)], at(1)).await.unwrap();
        crate::sync::put_cursor(&mut w, &mailbox_, &SyncCursor::Pop, at(1)).await.unwrap();
    });
    let (orphans, topics) =
        committed!(store, w => drop_folder(&mut w, &ada, "Archive").await.unwrap());
    assert_eq!(orphans, vec![alone]);
    assert!(topics.accounts.contains(&ada));
    assert_eq!(held(&store, &ada, "Archive").await, vec![]);
    assert_eq!(addresses(&store, shared).await, vec![imap("INBOX", 2)]);
    assert_eq!(rows(&store, "unreadable_imap").await, 0);
    assert_eq!(rows(&store, "sync_state").await, 0);
}

#[tokio::test]
async fn dropping_inbox_takes_a_pop3_accounts_addresses() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    map(&store, &ada, &pop("p"), one).await;
    committed!(store, w => unreadable::mark(&mut w, &ada, &[pop("q")], at(1)).await.unwrap());
    let (orphans, _) = committed!(store, w => drop_folder(&mut w, &ada, "INBOX").await.unwrap());
    assert_eq!(orphans, vec![one]);
    assert_eq!(rows(&store, "remote_pop3").await, 0);
    assert_eq!(rows(&store, "unreadable_pop3").await, 0);
}

#[tokio::test]
async fn an_account_removed_takes_its_remote_rows() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &pop("p"), one).await;
    map(&store, &ada, &jmap("j"), one).await;
    map(&store, &ada, &graph("INBOX", "g"), one).await;
    committed!(store, w => crate::account::remove(&mut w, &ada).await.unwrap());
    for table in ["remote_imap", "remote_pop3", "remote_graph", "remote_jmap"] {
        assert_eq!(rows(&store, table).await, 0, "{table}");
    }
}

async fn plan(store: &Store, sql: &str, arity: usize) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    let mut query = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
    for _ in 0..arity {
        query = query.bind(1_i64);
    }
    query
        .fetch_all(read.connection())
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect()
}

/// Whether a plan walks a whole table: a scan of a constant row or of a subquery is not one.
fn scans_a_table(steps: &[String]) -> bool {
    steps.iter().any(|step| {
        step.starts_with("SCAN") && !step.contains("CONSTANT ROW") && !step.contains("SUBQUERY")
    })
}

#[tokio::test]
async fn a_lookup_by_remote_address_and_by_message_walks_an_index() {
    let (_dir, store, _ada) = ada().await;
    let by_address = [
        ("imap", include_str!("../../sql/remote/get_imap.sql"), 3),
        ("pop3", include_str!("../../sql/remote/get_pop3.sql"), 2),
        ("graph", include_str!("../../sql/remote/get_graph.sql"), 3),
        ("jmap", include_str!("../../sql/remote/get_jmap.sql"), 2),
    ];
    for (name, sql, arity) in by_address {
        let steps = plan(&store, sql, arity).await;
        assert!(
            steps.iter().any(|step| step.starts_with("SEARCH")),
            "{name} by address: {steps:#?}"
        );
        assert!(!scans_a_table(&steps), "{name}: {steps:#?}");
    }
    let by_message = [
        (
            "imap",
            include_str!("../../sql/remote/addresses_of_imap.sql"),
            "remote_imap_message",
        ),
        (
            "pop3",
            include_str!("../../sql/remote/addresses_of_pop3.sql"),
            "remote_pop3_message",
        ),
        (
            "graph",
            include_str!("../../sql/remote/addresses_of_graph.sql"),
            "remote_graph_message",
        ),
        (
            "jmap",
            include_str!("../../sql/remote/addresses_of_jmap.sql"),
            "remote_jmap_message",
        ),
    ];
    for (name, sql, index) in by_message {
        let steps = plan(&store, sql, 1).await;
        assert!(
            steps.iter().any(|step| step.contains(index)),
            "{name} by message does not use {index}: {steps:#?}"
        );
        assert!(!scans_a_table(&steps), "{name}: {steps:#?}");
    }
    let steps = plan(&store, IS_ADDRESSED, 1).await;
    assert!(!scans_a_table(&steps), "{steps:#?}");
}

#[test]
fn every_address_of_a_mailbox_names_the_mailbox_it_is_held_under() {
    assert_eq!(mailbox_of(&imap("A/B", 1)), "A/B");
    assert_eq!(mailbox_of(&graph("G", "x")), "G");
    assert_eq!(mailbox_of(&pop("p")), "INBOX");
    assert_eq!(mailbox_of(&jmap("j")), "*");
}

#[tokio::test]
async fn a_write_that_changes_nothing_says_nothing() {
    let (_dir, store, ada) = ada().await;
    let (_, topics) = committed!(store, w => {
        forget(&mut w, &ada, &imap("INBOX", 1)).await.unwrap();
    });
    assert!(topics.is_empty());
}

#[tokio::test]
async fn forgetting_an_account_takes_what_its_servers_held_and_keeps_its_messages_and_the_rest() {
    let (_dir, store, ada) = ada().await;
    let bob = id("bob");
    fixture::add(&store, &bob, "bob@example.test").await;
    fixture::folders(&store, &bob, &["INBOX"]).await;
    let (one, doomed, waiting) = (
        message(&store, &ada).await,
        message(&store, &ada).await,
        message(&store, &ada).await,
    );
    let theirs = message(&store, &bob).await;
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &pop("p"), one).await;
    map(&store, &ada, &jmap("j"), one).await;
    map(&store, &ada, &graph("INBOX", "g"), one).await;
    map(&store, &ada, &imap("INBOX", 5), doomed).await;
    map(&store, &ada, &imap("INBOX", 6), waiting).await;
    map(&store, &bob, &imap("INBOX", 1), theirs).await;
    map(&store, &bob, &pop("bp"), theirs).await;
    let queued = fixture::bare_outbox(&store, &ada).await;
    committed!(store, w => {
        // A tombstone, a message waiting to be found, what could not be parsed, and where each
        // sync had got to.
        tombstone(&mut w, &ada, &[doomed], queued).await.unwrap();
        unmap(&mut w, &ada, &imap("INBOX", 6), Some("Archive")).await.unwrap();
        unreadable::mark(
            &mut w,
            &ada,
            &[imap("INBOX", 9), pop("q"), jmap("j2"), graph("INBOX", "g2")],
            at(1),
        )
        .await
        .unwrap();
        unreadable::mark(&mut w, &bob, &[imap("INBOX", 9)], at(1)).await.unwrap();
        crate::sync::put_cursor(&mut w, &mailbox(&ada, "INBOX"), &SyncCursor::Pop, at(1)).await.unwrap();
        crate::sync::put_cursor(&mut w, &mailbox(&ada, "Archive"), &SyncCursor::Pop, at(1)).await.unwrap();
        crate::sync::put_cursor(&mut w, &mailbox(&bob, "INBOX"), &SyncCursor::Pop, at(1)).await.unwrap();
    });
    assert_eq!(rows(&store, "unplaced").await, 1);
    // Hers are the one address and the tombstone; the message that waits has none.
    assert_eq!(rows(&store, "remote_imap").await, 3);
    assert_eq!(rows(&store, "sync_state").await, 3);

    let ((), topics) = committed!(store, w => forget_account(&mut w, &ada).await.unwrap());
    assert!(topics.accounts.contains(&ada));
    assert!(!topics.accounts.contains(&bob));
    // Only the other account's rows are left.
    for (table, left) in [
        ("remote_imap", 1),
        ("remote_pop3", 1),
        ("remote_graph", 0),
        ("remote_jmap", 0),
        ("unreadable_imap", 1),
        ("unreadable_pop3", 0),
        ("unreadable_graph", 0),
        ("unreadable_jmap", 0),
        ("unplaced", 0),
        ("sync_state", 1),
        // The messages stay, those of the account that was forgotten among them.
        ("message", 4),
    ] {
        assert_eq!(rows(&store, table).await, left, "{table}");
    }
    assert_eq!(addresses(&store, one).await, vec![]);
    assert_eq!(
        addresses(&store, theirs).await,
        vec![imap("INBOX", 1), pop("bp")]
    );
    let mut read = store.read().await.unwrap();
    assert!(!unplaced::is(&mut read, waiting).await.unwrap());
    drop(read);

    // Forgetting what is not there is no failure.
    committed!(store, w => forget_account(&mut w, &ada).await.unwrap());
}

#[tokio::test]
async fn where_a_message_is_listed_is_decided_by_its_addresses_and_the_work_queued_for_it() {
    let (_dir, store, ada) = ada().await;
    let (one, waiting, nowhere) = (
        message(&store, &ada).await,
        message(&store, &ada).await,
        message(&store, &ada).await,
    );
    map(&store, &ada, &imap("INBOX", 1), one).await;
    map(&store, &ada, &imap("Archive", 1), one).await;
    map(&store, &ada, &imap("INBOX", 2), one).await;
    map(&store, &ada, &imap("INBOX", 3), waiting).await;
    committed!(store, w => unmap(&mut w, &ada, &imap("INBOX", 3), Some("Archive")).await.unwrap());

    let mut read = store.read().await.unwrap();
    assert_eq!(
        placing(&mut read, one).await.unwrap(),
        Placing {
            addresses: vec![mailbox(&ada, "Archive"), mailbox(&ada, "INBOX")],
            ..Placing::default()
        },
        "a mailbox once, however many addresses it holds the message at"
    );
    assert_eq!(
        placing(&mut read, waiting).await.unwrap(),
        Placing {
            unplaced: true,
            ..Placing::default()
        }
    );
    assert_eq!(
        placing(&mut read, nowhere).await.unwrap(),
        Placing::default()
    );
    assert_eq!(
        placing(&mut read, MessageId::generate()).await.unwrap(),
        Placing::default(),
        "a message that is not held has nothing"
    );
    drop(read);

    // Moves and copies queued for it, each taking it to a folder.
    let file = |folder: &str| mail_domain::ProtoOp::File {
        remotes: vec![imap("INBOX", 1)],
        folder: folder.to_owned(),
    };
    let copy = |folder: &str| mail_domain::ProtoOp::Copy {
        remotes: vec![imap("INBOX", 1)],
        folder: folder.to_owned(),
    };
    let label = mail_domain::LabelId::generate();
    let filing = mail_domain::RemoteIntent::File {
        messages: vec![one],
        label,
    };
    let copying = mail_domain::RemoteIntent::Copy {
        messages: vec![one],
        label,
    };
    for (op, intent) in [
        (file("Archive"), &filing),
        (copy("Trash"), &copying),
        (copy("Trash"), &copying),
        (file("Trash"), &filing),
        (copy("Archive"), &copying),
    ] {
        committed!(store, w => {
            crate::outbox::enqueue(
                &mut w,
                &crate::outbox::Queued {
                    account: &ada,
                    op: &op,
                    intent,
                    raw: None,
                    messages: &[one],
                    undo: &mail_domain::Patch {
                        id: mail_domain::ChangeId::generate(),
                        changes: Vec::new(),
                    },
                    undo_blobs: &[],
                    forward: None,
                    now: at(1),
                },
            )
            .await
            .unwrap()
        });
    }
    let mut read = store.read().await.unwrap();
    let placed = placing(&mut read, one).await.unwrap();
    assert_eq!(placed.moving, ["Archive", "Trash"], "in the order queued");
    assert_eq!(
        placed.copying,
        [mailbox(&ada, "Archive"), mailbox(&ada, "Trash")],
        "each once, by path"
    );
    assert_eq!(placed.addresses.len(), 2);
}

/// The server put a moved or copied message in a folder no listing has brought yet: the folder is
/// held, so the new address is kept rather than refused.
#[tokio::test]
async fn a_move_or_copy_into_a_folder_not_yet_listed_holds_the_folder() {
    let (_dir, store, ada) = ada().await;
    let one = message(&store, &ada).await;
    let from = imap("INBOX", 1);
    map(&store, &ada, &from, one).await;
    let (to, copy) = (imap("Moved", 5), imap("Copied", 9));
    committed!(store, w => remap(&mut w, &ada, &from, &to).await.unwrap());
    committed!(store, w => copied(&mut w, &ada, &to, &copy).await.unwrap());
    let mut held = addresses(&store, one).await;
    held.sort_by_key(|remote| mailbox_of(remote).to_owned());
    assert_eq!(held, vec![copy, to]);
    let mut read = store.read().await.unwrap();
    for path in ["Moved", "Copied"] {
        assert!(
            crate::folder::get(&mut read, &ada, path)
                .await
                .unwrap()
                .is_some(),
            "{path} is held"
        );
    }
}
