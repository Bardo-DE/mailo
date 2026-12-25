use mail_domain::{
    AccountId, Body, Change, ChangeId, Fetched, Ingest, MailboxRef, MailboxRole, Message, ProtoOp,
    RemoteIntent, RemoteRef, UidValidity,
};
use mail_store::testing as seed;
use mail_store::{Store, blob, message, outbox};
use tempfile::TempDir;

use super::*;

/// A store with an account `jane` and one message of hers in the inbox at a JMAP address.
async fn filed_in_the_inbox() -> (TempDir, Store, AccountId, Fetched) {
    let (dir, store) = seed::open().await;
    let jane = seed::id("jane");
    seed::add(&store, &jane, "jane@example.test").await;
    let mut write = store.write().await.unwrap();
    let raw = blob::put(&mut write, b"From: sender@example.test\r\n\r\nbody")
        .await
        .unwrap();
    write.commit().await.unwrap();
    let message = Message {
        account: jane.clone(),
        body: Body::Present {
            text: Some("body".to_owned()),
            raw,
        },
        ..mail_domain::testing::message(1, "sender@example.test", "Subject", "")
    };
    let fetched = Fetched {
        remote: jmap("e1"),
        key: message.key.clone(),
        raw,
        message,
    };
    let ingest = Ingest {
        mailbox: MailboxRef {
            account: jane.clone(),
            path: mail_domain::JMAP_ALL.to_owned(),
        },
        validity: UidValidity::Same,
        cursor: None,
        messages: vec![fetched.clone()],
        flags: Vec::new(),
        labels: Vec::new(),
        label_names: Vec::new(),
        flag_colors: Vec::new(),
        reply_marks: Vec::new(),
        provider_threads: Vec::new(),
        gone: Vec::new(),
    };
    crate::write::ingest(&store, &jane, ingest, &[], seed::at(1))
        .await
        .unwrap();
    (dir, store, jane, fetched)
}

fn jmap(email_id: &str) -> RemoteRef {
    RemoteRef::Jmap {
        email_id: email_id.into(),
    }
}

async fn refiled(store: &Store, account: &AccountId, filed: &[(RemoteRef, MailboxRole)]) -> Patch {
    let mut write = store.write().await.unwrap();
    let patch = refile(&mut write, account, filed, seed::at(50))
        .await
        .unwrap();
    write.commit().await.unwrap();
    patch
}

async fn role_of(store: &Store, id: mail_domain::MessageId) -> MailboxRole {
    let mut read = store.read().await.unwrap();
    message::get(&mut read, id)
        .await
        .unwrap()
        .unwrap()
        .record
        .role
}

#[tokio::test]
async fn a_message_the_server_filed_elsewhere_moves_there() {
    let (_dir, store, jane, fetched) = filed_in_the_inbox().await;
    let id = fetched.message.id;

    let patch = refiled(&store, &jane, &[(jmap("e1"), MailboxRole::Trash)]).await;

    assert_eq!(
        patch.changes,
        [Change::MessageMailbox(id, MailboxRole::Trash)]
    );
    assert_eq!(role_of(&store, id).await, MailboxRole::Trash);
}

#[tokio::test]
async fn a_message_already_filed_there_and_an_address_with_no_message_are_left_alone() {
    let (_dir, store, jane, _fetched) = filed_in_the_inbox().await;

    let patch = refiled(
        &store,
        &jane,
        &[
            (jmap("e1"), MailboxRole::Inbox),
            (jmap("unknown"), MailboxRole::Trash),
        ],
    )
    .await;

    assert!(patch.changes.is_empty());
}

#[tokio::test]
async fn what_the_person_moved_that_the_server_has_not_confirmed_goes_back_on_top() {
    let (_dir, store, jane, fetched) = filed_in_the_inbox().await;
    let id = fetched.message.id;
    // The person archives it here, and the move is queued.
    let mut write = store.write().await.unwrap();
    message::set_role(&mut write, &[id], MailboxRole::Archive, seed::at(5))
        .await
        .unwrap();
    outbox::enqueue(
        &mut write,
        &outbox::Queued {
            account: &jane,
            op: &ProtoOp::SetFlags {
                remotes: Vec::new(),
                read: None,
                star: None,
            },
            intent: &RemoteIntent::SetMailbox {
                messages: vec![id],
                role: MailboxRole::Archive,
            },
            raw: None,
            messages: &[id],
            undo: &Patch {
                id: ChangeId::generate(),
                changes: Vec::new(),
            },
            undo_blobs: &[],
            forward: None,
            now: seed::at(5),
        },
    )
    .await
    .unwrap();
    write.commit().await.unwrap();

    // The next poll, before the server has the move, says it is still in the inbox.
    let patch = refiled(&store, &jane, &[(jmap("e1"), MailboxRole::Inbox)]).await;

    assert_eq!(
        patch.changes,
        [
            Change::MessageMailbox(id, MailboxRole::Inbox),
            Change::MessageMailbox(id, MailboxRole::Archive),
        ]
    );
    assert_eq!(role_of(&store, id).await, MailboxRole::Archive);
}
