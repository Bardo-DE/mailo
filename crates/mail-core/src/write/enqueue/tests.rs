use mail_domain::{
    AccountId, BlobHash, Change, ChangeId, Message, MessageId, Patch, ProtoOp, ReadState,
    RemoteIntent, RemoteRef, Star, ThreadId, UndoId,
};
use mail_store::testing::{self, Table, at, id};
use mail_store::{Store, message, outbox, remote};

use super::enqueue;

struct Seed {
    _dir: tempfile::TempDir,
    store: Store,
    ada: AccountId,
    /// The first two are on the server, at `INBOX` uids 1 and 2; the third is local.
    messages: [MessageId; 3],
}

fn remote_at(uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid,
    }
}

async fn seed() -> Seed {
    let (dir, store) = testing::open().await;
    let ada = id("ada");
    testing::add(&store, &ada, "ada@example.test").await;
    testing::folders(&store, &ada, &["INBOX", "Archive"]).await;
    let thread = ThreadId::generate();
    let records: Vec<_> = (1..=3).map(|n| testing::record(&ada, thread, n)).collect();
    testing::put(&store, &records).await;
    let messages = [records[0].id, records[1].id, records[2].id];
    let mut write = store.write().await.unwrap();
    for (uid, message) in [(1, messages[0]), (2, messages[1])] {
        remote::put(&mut write, &ada, &remote_at(uid), message)
            .await
            .unwrap();
    }
    write.commit().await.unwrap();
    Seed {
        _dir: dir,
        store,
        ada,
        messages,
    }
}

fn patch(changes: Vec<Change>) -> Patch {
    Patch {
        id: ChangeId::generate(),
        changes,
    }
}

fn mark_read(messages: &[MessageId]) -> RemoteIntent {
    RemoteIntent::SetFlags {
        messages: messages.to_vec(),
        read: Some(ReadState::Read),
        star: None,
    }
}

/// Queues `intent` in a transaction of its own and commits it.
async fn queue(
    seed: &Seed,
    intent: RemoteIntent,
    undo: &Patch,
    forward: Option<UndoId>,
) -> Option<mail_domain::OutboxId> {
    let mut write = seed.store.write().await.unwrap();
    let queued = enqueue(&mut write, &seed.ada, intent, undo, forward, at(1_000))
        .await
        .unwrap();
    write.commit().await.unwrap();
    queued
}

#[tokio::test]
async fn work_on_messages_the_server_does_not_hold_queues_nothing() {
    let seed = seed().await;
    let undo = patch(Vec::new());
    assert_eq!(
        queue(&seed, mark_read(&[seed.messages[2]]), &undo, None).await,
        None
    );
    assert_eq!(queue(&seed, mark_read(&[]), &undo, None).await, None);
    assert!(testing::outbox_ops(&seed.store, &seed.ada).await.is_empty());
    assert_eq!(testing::count(&seed.store, Table::PendingChange).await, 0);
}

#[tokio::test]
async fn work_on_messages_the_server_holds_is_addressed_to_them() {
    let seed = seed().await;
    let [held, other, local] = seed.messages;
    let act = ChangeId::generate();
    let undo = patch(vec![Change::MessageRead(held, ReadState::Unread)]);
    let queued = queue(&seed, mark_read(&[held, other, local]), &undo, Some(act))
        .await
        .unwrap();
    assert_eq!(
        testing::outbox_ops(&seed.store, &seed.ada).await,
        vec![ProtoOp::SetFlags {
            remotes: vec![remote_at(1), remote_at(2)],
            read: Some(ReadState::Read),
            star: None,
        }]
    );
    let mut read = seed.store.read().await.unwrap();
    let entry = outbox::get(&mut read, queued).await.unwrap().unwrap();
    // The message the server does not hold is not one the entry acts on.
    assert_eq!(entry.messages, vec![held, other]);
    assert_eq!(entry.forward, Some(act));
}

#[tokio::test]
async fn a_message_waiting_to_be_found_is_queued_with_no_address() {
    let seed = seed().await;
    let [_, other, _] = seed.messages;
    let mut write = seed.store.write().await.unwrap();
    remote::unmap(&mut write, &seed.ada, &remote_at(2), Some("Archive"))
        .await
        .unwrap();
    write.commit().await.unwrap();
    let intent = RemoteIntent::SetFlags {
        messages: vec![other],
        read: None,
        star: Some(Star::Starred),
    };
    assert!(
        queue(&seed, intent, &patch(Vec::new()), None)
            .await
            .is_some()
    );
    assert_eq!(
        testing::outbox_ops(&seed.store, &seed.ada).await,
        vec![ProtoOp::SetFlags {
            remotes: Vec::new(),
            read: None,
            star: Some(Star::Starred),
        }]
    );
}

#[tokio::test]
async fn a_label_is_the_name_the_server_knows_it_by() {
    let seed = seed().await;
    let [held, _, _] = seed.messages;
    let travel = testing::label(&seed.store, &seed.ada, "Travel").await;
    let undo = patch(Vec::new());
    queue(
        &seed,
        RemoteIntent::SetLabels {
            messages: vec![held],
            add: vec![travel],
            remove: Vec::new(),
        },
        &undo,
        None,
    )
    .await
    .unwrap();
    queue(
        &seed,
        RemoteIntent::File {
            messages: vec![held],
            label: travel,
        },
        &undo,
        None,
    )
    .await
    .unwrap();
    // A label that is not there leaves nothing to file into.
    let none = queue(
        &seed,
        RemoteIntent::File {
            messages: vec![held],
            label: mail_domain::LabelId::generate(),
        },
        &undo,
        None,
    )
    .await;
    assert_eq!(none, None);
    assert_eq!(
        testing::outbox_ops(&seed.store, &seed.ada).await,
        vec![
            ProtoOp::SetLabels {
                remotes: vec![remote_at(1)],
                add: vec!["Travel".to_owned()],
                remove: Vec::new(),
            },
            ProtoOp::File {
                remotes: vec![remote_at(1)],
                folder: "Travel".to_owned(),
            },
        ]
    );
}

#[tokio::test]
async fn what_the_changes_make_pending_is_written_with_the_entry() {
    let seed = seed().await;
    let [held, other, _] = seed.messages;
    queue(&seed, mark_read(&[held, other]), &patch(Vec::new()), None)
        .await
        .unwrap();
    assert_eq!(testing::count(&seed.store, Table::OutboxMessage).await, 2);
    assert_eq!(testing::count(&seed.store, Table::PendingChange).await, 2);
}

#[tokio::test]
async fn the_blobs_an_undo_would_restore_are_kept_with_the_entry() {
    let seed = seed().await;
    let [held, _, _] = seed.messages;
    let raw = BlobHash::of(b"the message as it was");
    let mut write = seed.store.write().await.unwrap();
    testing::blob(&mut write, raw).await;
    write.commit().await.unwrap();
    let mut restored = Message::from(testing::record(&seed.ada, ThreadId::generate(), 9));
    restored.body = mail_domain::Body::Present { text: None, raw };
    let undo = patch(vec![Change::MessageUpsert(Box::new(restored))]);
    let queued = queue(&seed, mark_read(&[held]), &undo, None).await.unwrap();
    let mut read = seed.store.read().await.unwrap();
    assert_eq!(
        outbox::undo_blobs(&mut read, queued).await.unwrap(),
        vec![raw]
    );
}

#[tokio::test]
async fn a_deletion_is_queued_and_leaves_the_messages_as_tombstones_waiting_on_it() {
    let seed = seed().await;
    let [_, doomed, _] = seed.messages;
    let queued = queue(
        &seed,
        RemoteIntent::Destroy {
            messages: vec![doomed],
        },
        &patch(Vec::new()),
        None,
    )
    .await
    .unwrap();
    let mut read = seed.store.read().await.unwrap();
    assert!(message::get(&mut read, doomed).await.unwrap().is_none());
    assert_eq!(
        remote::destroyed_by(&mut read, queued).await.unwrap(),
        vec![remote_at(2)]
    );
    drop(read);
    assert_eq!(
        testing::outbox_ops(&seed.store, &seed.ada).await,
        vec![ProtoOp::Destroy {
            remotes: vec![remote_at(2)]
        }]
    );
}

#[tokio::test]
async fn a_deletion_of_mail_the_server_never_held_leaves_the_messages_to_the_patch() {
    let seed = seed().await;
    let [_, _, local] = seed.messages;
    let queued = queue(
        &seed,
        RemoteIntent::Destroy {
            messages: vec![local],
        },
        &patch(Vec::new()),
        None,
    )
    .await;
    assert_eq!(queued, None);
    let mut read = seed.store.read().await.unwrap();
    assert!(message::get(&mut read, local).await.unwrap().is_some());
}

#[tokio::test]
async fn work_queued_and_dropped_with_its_transaction_leaves_nothing() {
    let seed = seed().await;
    let [held, _, _] = seed.messages;
    let mut write = seed.store.write().await.unwrap();
    let queued = enqueue(
        &mut write,
        &seed.ada,
        mark_read(&[held]),
        &patch(Vec::new()),
        None,
        at(1_000),
    )
    .await
    .unwrap();
    assert!(queued.is_some());
    drop(write);
    assert_eq!(testing::count(&seed.store, Table::Outbox).await, 0);
}
