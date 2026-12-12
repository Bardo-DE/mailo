use mail_domain::{
    AccountId, Body, Change, Import, Kept, LabelOrigin, MailboxRole, Message, MessageId,
    MessageKey, ReadState, ThreadId,
};
use mail_store::testing as seed;
use mail_store::{Store, blob, contact, label, message, remote};
use tempfile::TempDir;

use super::*;

/// A store holding the account mail is imported into, and nothing else.
async fn local() -> (TempDir, Store, AccountId) {
    let (dir, store) = seed::open().await;
    let local = seed::id("local");
    seed::add(&store, &local, "local@example.test").await;
    (dir, store, local)
}

/// Message `n` keyed `key`, with its bytes stored, as a file of mail gives it.
async fn kept(store: &Store, account: &AccountId, key: &str, n: u128, labels: &[&str]) -> Kept {
    let mut write = store.write().await.unwrap();
    let raw = blob::put(
        &mut write,
        format!("From: sender@example.test\r\n\r\nraw {n}").as_bytes(),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    let key = MessageKey::Rfc(seed::rfc(key));
    Kept {
        key: key.clone(),
        raw,
        message: Message {
            id: MessageId::generate(),
            thread: ThreadId::generate(),
            account: account.clone(),
            key,
            read: ReadState::Read,
            mailbox: MailboxRole::Archive,
            body: Body::Present {
                text: Some(format!("body {n}")),
                raw,
            },
            ..mail_domain::testing::message(n, "sender@example.test", &format!("Subject {n}"), "")
        },
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
    }
}

async fn imported(store: &Store, account: &AccountId, kept: Vec<Kept>) -> Patch {
    let mut write = store.write().await.unwrap();
    let patch = import(&mut write, account, Import { messages: kept }, seed::at(5))
        .await
        .unwrap();
    write.commit().await.unwrap();
    patch
}

fn added(patch: &Patch) -> usize {
    patch
        .changes
        .iter()
        .filter(|change| matches!(change, Change::MessageUpsert(_)))
        .count()
}

/// What the account holds: subject, how many labels, and how many server addresses.
async fn held(store: &Store, account: &AccountId) -> Vec<(String, usize, usize)> {
    let mut read = store.read().await.unwrap();
    let mut out = Vec::new();
    for id in seed::message_ids(store, account).await {
        let held = message::get(&mut read, id).await.unwrap().unwrap();
        let addresses = remote::addresses_of(&mut read, id).await.unwrap().len();
        out.push((held.record.subject, held.record.labels.len(), addresses));
    }
    out.sort();
    out
}

#[tokio::test]
async fn importing_twice_keeps_each_message_once_and_labels_only_grow() {
    let (_dir, store, local) = local().await;
    let a = kept(&store, &local, "a@x", 1, &["Receipts"]).await;
    let b = kept(&store, &local, "b@x", 2, &[]).await;
    let first = imported(&store, &local, vec![a.clone(), b.clone()]).await;
    assert_eq!(added(&first), 2);

    // The same file again, where one copy of `a` now also sits in another folder.
    let travel = kept(&store, &local, "a@x", 1, &["Travel"]).await;
    let second = imported(&store, &local, vec![a.clone(), travel, b]).await;

    assert_eq!(added(&second), 0, "nothing is kept twice");
    assert_eq!(
        second.changes.len(),
        1,
        "only the label that was not on it: {:?}",
        second.changes
    );
    assert_eq!(
        held(&store, &local).await,
        [
            ("Subject 1".to_owned(), 2, 0),
            ("Subject 2".to_owned(), 0, 0)
        ],
        "two labels on a, none on b, and no server address on either"
    );
    let mut read = store.read().await.unwrap();
    assert!(message::holds(&mut read, &local, &a.key).await.unwrap());
    let c = MessageKey::Rfc(seed::rfc("c@x"));
    assert!(!message::holds(&mut read, &local, &c).await.unwrap());
}

#[tokio::test]
async fn an_imported_label_is_the_persons_own() {
    let (_dir, store, local) = local().await;
    let a = kept(&store, &local, "a@x", 1, &["Receipts"]).await;

    imported(&store, &local, vec![a]).await;

    let mut read = store.read().await.unwrap();
    let labels = label::list(&mut read, &local).await.unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].name, "Receipts");
    assert_eq!(labels[0].origin, LabelOrigin::User);
}

#[tokio::test]
async fn an_imported_message_says_what_it_added() {
    let (_dir, store, local) = local().await;
    let a = kept(&store, &local, "a@x", 1, &["Receipts"]).await;

    let patch = imported(&store, &local, vec![a.clone()]).await;

    let mut read = store.read().await.unwrap();
    let receipts = label::by_name(&mut read, &local, "Receipts")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        patch.changes,
        [
            Change::MessageUpsert(Box::new(a.message.clone())),
            Change::MessageLabel(a.message.id, receipts.id, mail_domain::Membership::In),
        ]
    );
}

#[tokio::test]
async fn the_address_book_learns_from_imported_mail_once_per_message() {
    let (_dir, store, local) = local().await;
    let a = kept(&store, &local, "a@x", 1, &[]).await;

    imported(&store, &local, vec![a.clone()]).await;
    imported(&store, &local, vec![a]).await;

    let mut read = store.read().await.unwrap();
    let heard = contact::get(&mut read, "sender@example.test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(heard.received.count, 1);
}
