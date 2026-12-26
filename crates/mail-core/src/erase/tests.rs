use super::*;
use crate::support_tests::account;
use mail_domain::{Address, Body, ChangeId, Message, MessageKey, Patch, ReadState, Star, ThreadId};
use mail_logic::erase::Keep;

async fn accounts_of(store: &Store) -> mail_logic::accounts::Accounts {
    crate::gather::accounts(store, &Default::default())
        .await
        .unwrap()
}

/// Noon, 2026-09-28, and whole days from it.
fn day(n: i64) -> Timestamp {
    jiff::civil::date(2026, 9, 28)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
        + jiff::SignedDuration::from_hours(24 * n)
}

fn id(n: u128) -> MessageId {
    MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n))
}

fn thread(n: u128) -> ThreadId {
    ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n))
}

fn binned(role: MailboxRole, since: i64, soon: bool) -> Binned {
    Binned {
        message: id(1),
        thread: thread(1),
        account: account(),
        role,
        since: day(since),
        soon,
    }
}

/// Erasing's whole table: what is due, and what waits, on day 0.
#[test]
fn what_is_erased_and_what_waits() {
    let week = Policy {
        delete: Delete::ToTrash,
        trash: Keep::Week,
        spam: Keep::Day,
    };
    let now_mode = Policy {
        delete: Delete::Now,
        ..Policy::default()
    };
    use MailboxRole::{Inbox, Spam, Trash};
    use Settled::{Pending, Unplaced, Yes};
    // (case, policy, binned, settled, local, due)
    let cases: Vec<(&str, Policy, Binned, Settled, bool, bool)> = vec![
        (
            "in Trash a week",
            week,
            binned(Trash, -7, false),
            Yes,
            false,
            true,
        ),
        (
            "in Trash six days",
            week,
            binned(Trash, -6, false),
            Yes,
            false,
            false,
        ),
        (
            "in Spam a day",
            week,
            binned(Spam, -1, false),
            Yes,
            false,
            true,
        ),
        (
            "in Spam an hour",
            week,
            binned(Spam, 0, false),
            Yes,
            false,
            false,
        ),
        (
            "a move still on its way",
            week,
            binned(Trash, -30, false),
            Pending,
            false,
            false,
        ),
        (
            "not yet found on the server",
            week,
            binned(Trash, -30, false),
            Unplaced,
            false,
            false,
        ),
        (
            "local folders hold it wholly",
            week,
            binned(Trash, -30, false),
            Unplaced,
            true,
            true,
        ),
        (
            "kept always",
            Policy::default(),
            binned(Trash, -300, false),
            Yes,
            false,
            false,
        ),
        (
            "deleted now, reached Trash, past the Undo",
            now_mode,
            binned(Trash, -1, true),
            Yes,
            false,
            true,
        ),
        (
            "deleted now, reached Trash, Undo still on offer",
            now_mode,
            binned(Trash, 0, true),
            Yes,
            false,
            false,
        ),
        (
            "deleted now, still moving",
            now_mode,
            binned(Trash, 0, true),
            Pending,
            false,
            false,
        ),
        (
            "deleted now, then the setting went back",
            week,
            binned(Trash, 0, true),
            Yes,
            false,
            false,
        ),
        (
            "marked, but in Spam",
            now_mode,
            binned(Spam, 0, true),
            Yes,
            false,
            false,
        ),
        (
            "not a bin",
            week,
            binned(Inbox, -30, false),
            Yes,
            false,
            false,
        ),
    ];
    for (case, policy, one, settled, local, want) in cases {
        assert_eq!(due(&policy, &one, settled, local, day(0)), want, "{case}");
    }
}

fn message(n: u128, mailbox: MailboxRole) -> Message {
    Message {
        id: id(n),
        thread: thread(n),
        account: account(),
        key: MessageKey::Rfc(
            mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
        ),
        date: day(-400),
        from: Some(Address {
            name: None,
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: format!("subject {n}"),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")),
        read: ReadState::Read,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    }
}

/// A store holding message 1 in Trash and message 2 in Spam, each at an address on the server,
/// and message 3 in the inbox, all put there at the start of day 0.
async fn store() -> (tempfile::TempDir, Store) {
    let (dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), "me@example.test").await;
    mail_store::testing::folders(&store, &account(), &["Trash", "Junk", "INBOX"]).await;
    let mut write = store.write().await.unwrap();
    for (n, mailbox, folder) in [
        (1, MailboxRole::Trash, "Trash"),
        (2, MailboxRole::Spam, "Junk"),
        (3, MailboxRole::Inbox, "INBOX"),
    ] {
        crate::write::apply(
            &mut write,
            &account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::MessageUpsert(Box::new(message(n, mailbox)))],
            },
            day(0),
        )
        .await
        .unwrap();
        mail_store::remote::put(
            &mut write,
            &account(),
            &mail_domain::RemoteRef::Imap {
                mailbox: folder.to_owned(),
                uidvalidity: 1,
                uid: n as u32,
            },
            id(n),
        )
        .await
        .unwrap();
    }
    write.commit().await.unwrap();
    (dir, store)
}

/// Whether the store holds message `n`.
async fn holds(store: &Store, n: u128) -> bool {
    let mut read = store.read().await.unwrap();
    crate::read::message(&mut read, id(n))
        .await
        .unwrap()
        .is_some()
}

/// Time in Trash counts from when the message went there, not from its date: a year-old message
/// is not erased on sight, and is a week later. Spam keeps its own time, and the inbox is never
/// touched.
#[tokio::test]
async fn a_week_in_trash_is_counted_from_when_it_went_there() {
    let (_dir, store) = store().await;
    let policy = Policy {
        delete: Delete::ToTrash,
        trash: Keep::Week,
        spam: Keep::Always,
    };
    assert!(
        sweep(&store, &accounts_of(&store).await, &policy, day(0))
            .await
            .is_empty(),
        "erased on sight"
    );
    assert!(
        sweep(&store, &accounts_of(&store).await, &policy, day(6))
            .await
            .is_empty(),
        "erased early"
    );
    assert_eq!(
        sweep(&store, &accounts_of(&store).await, &policy, day(7)).await,
        vec![id(1)]
    );
    assert!(!holds(&store, 1).await, "still here");
    assert!(holds(&store, 2).await, "Spam was erased");
    assert!(holds(&store, 3).await, "the inbox was erased");
    let destroys = mail_store::testing::outbox_ops(&store, &account())
        .await
        .into_iter()
        .filter(|op| matches!(op, mail_domain::ProtoOp::Destroy { .. }))
        .count();
    assert_eq!(destroys, 1, "the server is told once");
}

/// Under "Delete deletes it now", what Delete moved is erased by the next sweep once the move
/// has reached the server, and not before; what was in Trash already keeps its time.
#[tokio::test]
async fn deleting_now_erases_once_the_move_has_landed() {
    let (_dir, store) = store().await;
    let policy = Policy {
        delete: Delete::Now,
        ..Policy::default()
    };
    // Delete's move is stamped by the clock of the act, so the sweeps are timed from it.
    let start = Timestamp::now();
    let later = |days: i64| start + jiff::SignedDuration::from_hours(24 * days);
    // A server that files mail in named folders, so Delete's move is queued for it.
    let caps = mail_domain::AccountCaps {
        archive: mail_domain::ArchiveMeans::MoveToFolder("Archive".to_owned()),
        ..crate::support_tests::caps()
    };
    let mut write = store.write().await.unwrap();
    mail_store::account::put_caps(&mut write, &account(), &caps)
        .await
        .unwrap();
    mail_store::folder::pick_role(&mut write, &account(), MailboxRole::Trash, Some("Trash"))
        .await
        .unwrap();
    mail_store::folder::pick_role(&mut write, &account(), MailboxRole::Spam, Some("Junk"))
        .await
        .unwrap();
    write.commit().await.unwrap();
    // Message 1 was in Trash already; Delete moves message 3 there now.
    assert!(
        sweep(&store, &accounts_of(&store).await, &policy, later(0))
            .await
            .is_empty()
    );
    let undo = crate::act::perform(
        &store,
        mail_domain::On::Conversation(thread(3)),
        mail_domain::Op::Trash,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("moved to Trash");
    let mut write = store.write().await.unwrap();
    mark_deleted(&mut write, &[undo], later(0)).await.unwrap();
    write.commit().await.unwrap();
    assert!(
        sweep(&store, &accounts_of(&store).await, &policy, later(0))
            .await
            .is_empty(),
        "erased before the move reached the server"
    );
    // The server took the move: nothing waits, and it holds the message in Trash.
    mail_store::testing::clear_outbox(&store).await;
    let at = |mailbox: &str| mail_domain::RemoteRef::Imap {
        mailbox: mailbox.to_owned(),
        uidvalidity: 1,
        uid: 3,
    };
    let mut write = store.write().await.unwrap();
    mail_store::remote::remap(&mut write, &account(), &at("INBOX"), &at("Trash"))
        .await
        .unwrap();
    write.commit().await.unwrap();
    assert!(
        sweep(&store, &accounts_of(&store).await, &policy, later(0))
            .await
            .is_empty(),
        "erased inside the Undo the Delete offered"
    );
    assert_eq!(
        sweep(&store, &accounts_of(&store).await, &policy, later(1)).await,
        vec![id(3)]
    );
    assert!(holds(&store, 1).await, "what was there already went too");
}

/// A message trashed, restored and trashed again between two sweeps starts its time again: the
/// store counts from when it last went there.
#[tokio::test]
async fn a_message_that_leaves_trash_and_returns_between_sweeps_starts_again() {
    let (_dir, store) = store().await;
    let policy = Policy {
        delete: Delete::ToTrash,
        trash: Keep::Week,
        spam: Keep::Always,
    };
    assert!(
        sweep(&store, &accounts_of(&store).await, &policy, day(0))
            .await
            .is_empty()
    );
    let move_to = async |role| {
        let mut write = store.write().await.unwrap();
        crate::write::apply(
            &mut write,
            &account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![mail_domain::Change::MessageMailbox(id(1), role)],
            },
            day(7),
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
    };
    move_to(MailboxRole::Inbox).await;
    move_to(MailboxRole::Trash).await;
    assert!(
        sweep(&store, &accounts_of(&store).await, &policy, day(7))
            .await
            .is_empty(),
        "it kept the time from before it left"
    );
    assert_eq!(
        sweep(&store, &accounts_of(&store).await, &policy, day(14)).await,
        vec![id(1)]
    );
}
