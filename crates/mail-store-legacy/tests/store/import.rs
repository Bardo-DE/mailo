//! `Store::import`: mail no server holds, kept once, with labels that only grow, and never a
//! `remote_map` row — on both stores, with the same answers.

use crate::support::*;
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_store_legacy::testing::{in_memory, seed_account};
use mail_store_legacy::{MemoryStore, SqliteStore, Store};

fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b1"))
}

/// Stored bytes for message `n`, so the body's foreign key holds.
fn raw(store: &SqliteStore, n: i64) -> BlobId {
    store.blobs().put(format!("raw {n}").as_bytes()).unwrap()
}

/// A store holding the account mail is imported into, and nothing else.
fn sqlite() -> SqliteStore {
    let store = in_memory();
    seed_account(&store, acct_account(), "local folders");
    store
}

fn kept(key: &str, n: i64, raw: BlobId, labels: &[&str]) -> Kept {
    Kept {
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(key).unwrap()),
        raw,
        message: Message {
            id: MessageId::generate(),
            thread: ThreadId::generate(),
            account: acct_account(),
            key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(key).unwrap()),
            date: at(n),
            subject: format!("Subject {n}"),
            rfc_message_id: mail_domain::RfcMessageId::parse(key),
            read: ReadState::Read,
            mailbox: MailboxRole::Archive,
            body: Body::Present {
                text: Some(format!("body {n}")),
                raw,
            },
            ..message(0)
        },
        labels: labels.iter().map(|l| (*l).to_owned()).collect(),
    }
}

fn added(patch: &Patch) -> usize {
    patch
        .changes
        .iter()
        .filter(|c| matches!(c, Change::MessageUpsert(_)))
        .count()
}

/// What a store holds for the account, in a comparable form: subject, labels by name, and
/// whether the server knows of it.
fn held(store: &dyn Store) -> Vec<(String, usize, usize)> {
    let page = store
        .threads(
            &Query {
                filter: Filter::Account(acct_account()),
                sort: Sort {
                    property: Property::Date,
                    dir: SortDir::Asc,
                },
                page: PageReq {
                    after: None,
                    limit: 100,
                },
            },
            at(1000),
        )
        .unwrap();
    let mut out = Vec::new();
    for summary in page.items {
        for id in store.thread(summary.id).unwrap().messages {
            let message = store.message(id).unwrap();
            let remotes = store.remotes_of(id).unwrap().len();
            out.push((message.subject, message.labels.len(), remotes));
        }
    }
    out.sort();
    out
}

fn run(store: &dyn Store, raws: [BlobId; 2]) -> Vec<(String, usize, usize)> {
    let [ra, rb] = raws;
    let first = store
        .import(
            acct_account(),
            Import {
                messages: vec![kept("a@x", 1, ra, &["Receipts"]), kept("b@x", 2, rb, &[])],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();
    assert_eq!(added(&first), 2);

    // The same file again, where one copy of `a` now also sits in another folder.
    let second = store
        .import(
            acct_account(),
            Import {
                messages: vec![
                    kept("a@x", 1, ra, &["Receipts"]),
                    kept("a@x", 1, ra, &["Travel"]),
                    kept("b@x", 2, rb, &[]),
                ],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();
    assert_eq!(added(&second), 0, "nothing is kept twice");
    assert!(
        store
            .holds(
                acct_account(),
                &MessageKey::Rfc(mail_domain::RfcMessageId::parse("a@x").unwrap())
            )
            .unwrap()
    );
    assert!(
        !store
            .holds(
                acct_account(),
                &MessageKey::Rfc(mail_domain::RfcMessageId::parse("c@x").unwrap())
            )
            .unwrap()
    );
    held(store)
}

#[test]
fn importing_twice_keeps_each_message_once_and_labels_only_grow_in_both_stores() {
    let sqlite = sqlite();
    let raws = [raw(&sqlite, 1), raw(&sqlite, 2)];
    let out = run(&sqlite, raws);
    assert_eq!(
        out,
        vec![
            ("Subject 1".to_owned(), 2, 0),
            ("Subject 2".to_owned(), 0, 0),
        ],
        "two labels on a, none on b, and no server address on either"
    );
    assert_eq!(run(&MemoryStore::new(), raws), out);
}

#[test]
fn an_imported_label_is_the_users_own() {
    let sqlite = sqlite();
    sqlite
        .import(
            acct_account(),
            Import {
                messages: vec![kept("a@x", 1, raw(&sqlite, 1), &["Receipts"])],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();
    let labels = sqlite.labels(acct_account()).unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].name, "Receipts");
    assert_eq!(labels[0].origin, LabelOrigin::User);
}

#[test]
fn nothing_done_to_imported_mail_is_queued_for_a_server() {
    let sqlite = sqlite();
    let imported = sqlite
        .import(
            acct_account(),
            Import {
                messages: vec![kept("a@x", 1, raw(&sqlite, 1), &[])],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();
    let Some(Change::MessageUpsert(message)) = imported.changes.first() else {
        panic!("{imported:?}");
    };
    let queued = sqlite
        .enqueue(
            acct_account(),
            RemoteIntent::SetFlags {
                messages: vec![message.id],
                read: Some(ReadState::Unread),
                star: None,
            },
            &patch(vec![]),
            at(5),
        )
        .unwrap();
    assert_eq!(queued, None);
}

#[test]
fn an_upload_resolves_to_the_same_append_on_both_stores() {
    let sqlite = sqlite();
    let memory = MemoryStore::new();
    memory
        .import(
            acct_account(),
            Import { messages: vec![] },
            jiff::Timestamp::now(),
        )
        .unwrap();
    let intent = RemoteIntent::Append {
        mailbox: MailboxRef {
            account: acct_account(),
            path: "Archive".into(),
        },
        flags: vec![SystemFlag::Seen],
        date: Some(at(3)),
        raw: BlobId::generate(),
    };
    let undo = patch(vec![]);
    for store in [&sqlite as &dyn Store, &memory] {
        store
            .enqueue(acct_account(), intent.clone(), &undo, at(4))
            .unwrap()
            .expect("an upload addresses no existing message and is always queued");
        let due = store.outbox_due(acct_account(), at(4)).unwrap();
        let RemoteIntent::Append {
            mailbox,
            flags,
            date,
            raw,
        } = intent.clone()
        else {
            unreachable!()
        };
        assert_eq!(
            due.last().map(|e| e.op.clone()),
            Some(ProtoOp::Append {
                mailbox,
                flags,
                date,
                raw
            })
        );
    }
}
