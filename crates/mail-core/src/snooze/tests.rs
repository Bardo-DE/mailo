use super::*;
use crate::client::Query as _;
use crate::client::query::{Conversations, Found, Which};
use crate::support_tests::account;
use mail_domain::{
    Address, Body, Change, ChangeId, Message, MessageId, MessageKey, Patch, ReadState, Star,
};
use mail_logic::notify::{Interest, Notification, Opens};
use mail_logic::scope::Scope;
use std::sync::Mutex;

const ME: &str = "me@example.test";

/// Noon on a Monday, 2026-09-28, and whole days from it.
fn day(n: i64) -> Timestamp {
    jiff::civil::date(2026, 9, 28)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
        + jiff::SignedDuration::from_hours(24 * n)
}

fn thread(n: u128) -> ThreadId {
    ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n))
}

/// A store with the one account and a read message in the inbox for each of the conversations
/// 1 to `count`, each a day newer than the one before.
async fn store(count: u8) -> (tempfile::TempDir, Store) {
    let (dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), ME).await;
    for n in 1..=count {
        let number = u128::from(n);
        let message = Message {
            id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + number)),
            thread: thread(number),
            account: account(),
            key: MessageKey::Rfc(
                mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
            ),
            date: day(i64::from(n) - 20),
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
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            body: Body::Absent,
            attachments: vec![],
        };
        let mut write = store.write().await.unwrap();
        crate::write::apply(
            &mut write,
            &account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::MessageUpsert(Box::new(message))],
            },
            day(-20),
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
    }
    (dir, store)
}

async fn put_off(store: &Store, n: u128, until: Timestamp) {
    let mut write = store.write().await.unwrap();
    set(
        &mut write,
        thread(n),
        Op::SetSnooze(Snooze::Until(until)),
        day(-1),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
}

fn inbox(dir: SortDir, limit: u32) -> Query {
    Query {
        filter: mail_logic::mailbox_filter::for_role(MailboxRole::Inbox),
        sort: Sort {
            property: Property::Date,
            dir,
        },
        page: PageReq { after: None, limit },
    }
}

async fn found(store: &Store, which: Which, now: Timestamp) -> Found {
    let mut read = store.read().await.unwrap();
    Conversations {
        scope: Scope::All,
        which,
    }
    .run(&mut read, now)
    .await
    .unwrap()
}

fn numbers(found: &Found) -> Vec<u128> {
    found
        .threads
        .iter()
        .map(|row| row.id.as_uuid().as_u128() - 0x7000)
        .collect()
}

#[tokio::test]
async fn a_snooze_that_ended_is_on_top_of_the_inbox_until_opened() {
    let (_dir, store) = store(4).await;
    put_off(&store, 1, day(2)).await;
    put_off(&store, 2, day(1)).await;
    let listed = |dir, limit| {
        let which = Which::WithReturned {
            query: inbox(dir, limit),
            returned: Filter::All,
        };
        found(&store, which, day(3))
    };
    // The one back last first, then the rest newest first, each once.
    assert_eq!(numbers(&listed(SortDir::Desc, 50).await), [1, 2, 4, 3]);
    // A page that does not reach them has them on top all the same.
    assert_eq!(numbers(&listed(SortDir::Desc, 1).await), [1, 2, 4]);
    // Any other order is the list's own.
    assert_eq!(numbers(&listed(SortDir::Asc, 50).await), [1, 2, 3, 4]);
    assert_eq!(listed(SortDir::Asc, 50).await.above, []);
    // A message to a row.
    let singles = found(
        &store,
        Which::InboxSingles(inbox(SortDir::Desc, 50)),
        day(3),
    )
    .await;
    assert_eq!(numbers(&singles), [1, 2, 4, 3]);
    assert_eq!(singles.messages.len(), 4);
    assert_eq!(singles.above.len(), 2);

    crate::history::record(&store, thread(1), day(3)).await;
    assert_eq!(numbers(&listed(SortDir::Desc, 50).await), [2, 4, 3, 1]);
}

/// Records what it was asked to show, and mutes what it is told to.
#[derive(Default)]
struct Recorder {
    shown: Mutex<Vec<Notification>>,
    muted: Vec<String>,
}

impl Notifier for Recorder {
    fn show(&self, notification: &Notification) {
        self.shown.lock().unwrap().push(notification.clone());
    }

    fn interest(&self) -> Interest {
        Interest {
            muted: self.muted.clone(),
            ..Interest::default()
        }
    }
}

async fn said(store: &Store, recorder: &Recorder, whom: Whom, now: Timestamp) -> Vec<Notification> {
    announce_back(store, Some(recorder), whom, now)
        .await
        .unwrap();
    std::mem::take(&mut *recorder.shown.lock().unwrap())
}

#[tokio::test]
async fn a_snooze_that_ended_is_said_once_and_again_only_when_put_off_again() {
    let (_dir, store) = store(1).await;
    let recorder = Recorder::default();
    put_off(&store, 1, day(2)).await;
    assert_eq!(said(&store, &recorder, Whom::Everyone, day(1)).await, []);
    let first = said(&store, &recorder, Whom::Everyone, day(2)).await;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].opens, Opens::Thread(thread(1)));
    assert_eq!(said(&store, &recorder, Whom::Everyone, day(3)).await, []);
    put_off(&store, 1, day(4)).await;
    assert_eq!(
        said(&store, &recorder, Whom::Everyone, day(5)).await.len(),
        1
    );
}

#[tokio::test]
async fn a_muted_account_and_a_sender_who_is_no_vip_are_not_said_later_either() {
    let (_dir, store) = store(2).await;
    let muted = Recorder {
        muted: vec![ME.to_owned()],
        ..Recorder::default()
    };
    put_off(&store, 1, day(1)).await;
    assert_eq!(said(&store, &muted, Whom::Everyone, day(2)).await, []);
    let recorder = Recorder::default();
    assert_eq!(said(&store, &recorder, Whom::Everyone, day(2)).await, []);
    put_off(&store, 2, day(1)).await;
    assert_eq!(said(&store, &recorder, Whom::Vips, day(2)).await, []);
    assert_eq!(said(&store, &recorder, Whom::Everyone, day(2)).await, []);
}
