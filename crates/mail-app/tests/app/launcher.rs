//! The launcher's unread count against a real store: what it counts, and that it moves when the
//! mail does. Nothing here reaches a desktop; the message the count becomes is a table in
//! `launcher/unity.rs`.

use jiff::Timestamp;
use mail_app::cli::session::unread;
use mail_core::Store;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::snooze;
use mail_core::{Arrival, absorb};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::notify::Places;
use mail_logic::scope::Scope;
use mail_os::launcher::Unread;

fn acct_work() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
}
fn acct_home() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b2"))
}

fn now() -> Timestamp {
    jiff::civil::date(2026, 9, 27)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

async fn arrive(store: &Store, account: AccountId, id: &str, extra: &str) {
    let raw = format!(
        "From: ada@example.test\r\nSubject: about {id}\r\nMessage-ID: <{id}@example.test>\r\n\
         {extra}Date: Sat, 26 Sep 2026 12:00:00 +0000\r\n\r\nbody\r\n"
    );
    absorb(
        store,
        account.clone(),
        MailboxRef {
            account,
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: id.to_owned(),
            },
            raw: raw.into_bytes(),
        }],
        false,
        now(),
    )
    .await
    .unwrap();
}

/// Work has three unread conversations in its inbox; Home has one, of two unread messages.
async fn seeded() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("mail.db")).await.unwrap();
    for (account, address) in [(acct_work(), "me@work.test"), (acct_home(), "me@home.test")] {
        seed::add(&store, &account, address).await;
    }
    for id in ["w1", "w2", "w3"] {
        arrive(&store, acct_work(), id, "").await;
    }
    arrive(&store, acct_home(), "h1", "").await;
    arrive(
        &store,
        acct_home(),
        "h2",
        "In-Reply-To: <h1@example.test>\r\nReferences: <h1@example.test>\r\n",
    )
    .await;
    (store, dir)
}

/// The thread holding the message `<id@example.test>`, and that message.
async fn find(store: &Store, id: &str) -> (ThreadId, MessageId) {
    let query = Query {
        filter: Filter::All,
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: 50,
        },
    };
    let page = in_read!(store, |read| mail_core::read::threads(
        &mut read,
        &query,
        now()
    )
    .await
    .unwrap());
    for summary in page.items {
        let thread = in_read!(store, |read| mail_core::read::thread(&mut read, summary.id)
            .await
            .unwrap()
            .expect("the thread is held"));
        for message in thread.messages {
            let held = in_read!(store, |read| mail_core::read::message(&mut read, message)
                .await
                .unwrap()
                .expect("the message is held"));
            if held.rfc_message_id.as_ref().map(|id| id.as_str())
                == Some(format!("{id}@example.test").as_str())
            {
                return (summary.id, message);
            }
        }
    }
    panic!("no message {id}");
}

async fn change(store: &Store, account: AccountId, change: Change) {
    in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &account,
        &Patch {
            id: ChangeId::generate(),
            changes: vec![change],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
}

/// The count over the accounts named.
async fn count(store: &Store, scope: &[AccountId]) -> u64 {
    unread(
        store,
        &Scope::Accounts(scope.to_vec()),
        now(),
        Places::Inbox,
    )
    .await
    .unwrap()
    .0
}

#[tokio::test]
async fn it_counts_unread_conversations_in_the_space_s_accounts() {
    let (store, _dir) = seeded().await;
    let cases: Vec<(&str, Vec<AccountId>, u64)> = vec![
        ("a Space of no account", vec![], 0),
        ("a Space of Work", vec![acct_work()], 3),
        (
            "a Space of Home: two unread messages, one conversation",
            vec![acct_home()],
            1,
        ),
        ("a Space naming both", vec![acct_work(), acct_home()], 4),
    ];
    for (name, scope, expect) in cases {
        assert_eq!(count(&store, &scope).await, expect, "{name}");
    }
    assert_eq!(
        unread(&store, &Scope::All, now(), Places::Inbox)
            .await
            .unwrap(),
        Unread(4),
        "every account"
    );
}

#[tokio::test]
async fn reading_snoozing_or_archiving_one_takes_it_off_the_count() {
    let (store, _dir) = seeded().await;
    let before = count(&store, &[acct_work()]).await;

    let (_, w1) = find(&store, "w1").await;
    change(
        &store,
        acct_work(),
        Change::MessageRead(w1, ReadState::Read),
    )
    .await;
    assert_eq!(count(&store, &[acct_work()]).await, before - 1, "read");

    let (w2, _) = find(&store, "w2").await;
    snooze::snooze(&store, w2, "tomorrow", now()).await.unwrap();
    assert_eq!(count(&store, &[acct_work()]).await, before - 2, "snoozed");

    let (_, w3) = find(&store, "w3").await;
    change(
        &store,
        acct_work(),
        Change::MessageMailbox(w3, MailboxRole::Archive),
    )
    .await;
    assert_eq!(count(&store, &[acct_work()]).await, before - 3, "archived");

    // Home was not touched, and one of its two unread messages read leaves its conversation
    // unread.
    let home = count(&store, &[acct_home()]).await;
    let (_, h2) = find(&store, "h2").await;
    change(
        &store,
        acct_home(),
        Change::MessageRead(h2, ReadState::Read),
    )
    .await;
    assert_eq!(
        count(&store, &[acct_home()]).await,
        home,
        "half read is still unread"
    );

    // And back: the snooze wakes by itself, the unread count with it.
    let later = now() + jiff::SignedDuration::from_hours(24 * 3);
    assert_eq!(
        unread(
            &store,
            &Scope::Accounts(vec![acct_work()]),
            later,
            Places::Inbox
        )
        .await
        .unwrap(),
        Unread(1)
    );
}
