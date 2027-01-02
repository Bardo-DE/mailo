use super::*;
use crate::support_tests::account;
use mail_domain::id::account_id_from_uuid;
use mail_domain::{
    Address, Body, Change, ChangeId, MailboxRole, MessageId, MessageKey, Patch, ReadState, Star,
};
use mail_domain::{Draft, Message, SendState};
use mail_logic::follow_up::{on_top, returned_words};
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

/// A store with the one account and the identity it sends as.
async fn store() -> (tempfile::TempDir, Store) {
    let (dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), ME).await;
    mail_store::testing::add_identity(&store, &account(), ME, mail_domain::IsDefault::Default)
        .await;
    (dir, store)
}

/// A message in thread `t`, from `from`, at `at`, filed as `role`.
fn message(n: u128, t: ThreadId, from: &str, at: Timestamp, role: MailboxRole) -> Message {
    Message {
        id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n)),
        thread: t,
        account: account(),
        key: MessageKey::Rfc(
            mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
        ),
        date: at,
        from: Some(Address {
            name: None,
            email: from.parse().unwrap(),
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
        mailbox: role,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    }
}

async fn put(store: &Store, message: Message) {
    let mut write = store.write().await.unwrap();
    crate::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::MessageUpsert(Box::new(message))],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
}

async fn summary(store: &Store, t: ThreadId) -> ThreadSummary {
    let mut read = store.read().await.unwrap();
    crate::read::summary(&mut read, t).await.unwrap().unwrap()
}

async fn state(store: &Store, t: ThreadId) -> FollowUp {
    summary(store, t).await.follow_up
}

/// The conversations with a reminder, as [`reminders`] lists them.
async fn reminded(store: &Store) -> Vec<ThreadSummary> {
    let mut read = store.read().await.unwrap();
    reminders(&mut read).await.unwrap()
}

async fn returned_at(store: &Store, now: Timestamp) -> Vec<ThreadSummary> {
    let mut read = store.read().await.unwrap();
    returned(&mut read, &Filter::All, now).await
}

async fn held_now(store: &Store) -> Vec<Held> {
    let mut read = store.read().await.unwrap();
    held(&mut read).await
}

/// A reminder set on `t` the way a composer's does once its message has left.
async fn remind_on(store: &Store, t: ThreadId, op: Op, now: Timestamp) {
    let mut write = store.write().await.unwrap();
    crate::snooze::set(&mut write, t, op, now).await.unwrap();
    write.commit().await.unwrap();
}

/// Records what it was asked to show.
#[derive(Default)]
struct Recorder(Mutex<Vec<Notification>>);

impl Notifier for Recorder {
    fn show(&self, notification: &Notification) {
        self.0.lock().unwrap().push(notification.clone());
    }
}

#[tokio::test]
async fn no_reply_brings_it_back_at_its_time_once_and_a_reply_clears_it_quietly() {
    let (_dir, store) = store().await;
    let quiet = thread(1);
    let answered = thread(2);
    put(&store, message(1, quiet, ME, day(0), MailboxRole::Sent)).await;
    put(&store, message(2, answered, ME, day(0), MailboxRole::Sent)).await;
    for t in [quiet, answered] {
        remind_on(&store, t, remind(day(3), day(0)), day(0)).await;
    }
    let recorder = Recorder::default();
    let shown = || recorder.0.lock().unwrap().len();

    // Day 1: someone answers the second.
    put(
        &store,
        message(3, answered, "ada@example.test", day(1), MailboxRole::Inbox),
    )
    .await;
    let swept = sweep_and_announce(&store, Some(&recorder), day(1))
        .await
        .unwrap();
    assert_eq!(
        swept.cleared,
        vec![answered],
        "the answer clears it at once"
    );
    assert_eq!(state(&store, answered).await, FollowUp::Inactive);
    assert_eq!(state(&store, quiet).await, remind_state(day(3), day(0)));
    assert!(swept.returned.is_empty());
    assert_eq!(shown(), 0, "clearing is quiet");

    // A second before its time: still waiting, and not in the inbox.
    let before = day(3) - jiff::SignedDuration::from_secs(1);
    assert!(!sweep(&store, before).await.unwrap().changed());
    assert_eq!(returned_at(&store, before).await, Vec::new());

    // At its time, nobody has answered the first: back, announced once.
    let swept = sweep_and_announce(&store, Some(&recorder), day(3))
        .await
        .unwrap();
    let back = FollowUp::Returned {
        at: day(3),
        set: day(0),
    };
    assert_eq!(state(&store, quiet).await, back);
    assert_eq!(
        swept.returned.iter().map(|s| s.id).collect::<Vec<_>>(),
        vec![quiet]
    );
    assert_eq!(shown(), 1);
    let said = recorder.0.lock().unwrap()[0].clone();
    assert_eq!(said.summary, "No reply yet");
    assert_eq!(said.body, "subject 1");
    assert_eq!(said.opens, Opens::Thread(quiet));
    // On top of the inbox, though it holds only what the user sent.
    let top = returned_at(&store, day(3)).await;
    assert_eq!(top.iter().map(|s| s.id).collect::<Vec<_>>(), vec![quiet]);
    let listed = on_top(top, vec![summary(&store, answered).await]);
    assert_eq!(
        listed.iter().map(|s| s.id).collect::<Vec<_>>(),
        vec![quiet, answered]
    );
    assert_eq!(returned_words(&listed[0].follow_up), Some("No reply yet"));

    // The next sweep, or the next launch's, says nothing again.
    let again = sweep_and_announce(&store, Some(&recorder), day(4))
        .await
        .unwrap();
    assert!(!again.changed(), "{again:?}");
    assert_eq!(shown(), 1, "announced once");

    // A late answer clears the returned one too, and it leaves the top of the inbox.
    put(
        &store,
        message(4, quiet, "grace@example.test", day(5), MailboxRole::Inbox),
    )
    .await;
    let swept = sweep(&store, day(5)).await.unwrap();
    assert_eq!(swept.cleared, vec![quiet]);
    assert_eq!(returned_at(&store, day(5)).await, Vec::new());
    assert_eq!(reminded(&store).await, Vec::new());
}

fn remind_state(at: Timestamp, set: Timestamp) -> FollowUp {
    FollowUp::Until { at, set }
}

#[tokio::test]
async fn a_reminder_that_came_due_while_mailo_was_closed_comes_back_at_the_first_sweep() {
    let (_dir, store) = store().await;
    let t = thread(1);
    put(&store, message(1, t, ME, day(0), MailboxRole::Sent)).await;
    remind_on(&store, t, remind(day(1), day(0)), day(0)).await;
    assert_eq!(next_due(&store).await, Some(day(1)));
    // Nothing ran on day 1. The first sweep after is a week later.
    let swept = sweep(&store, day(8)).await.unwrap();
    assert_eq!(swept.returned.len(), 1);
    assert_eq!(
        state(&store, t).await,
        FollowUp::Returned {
            at: day(1),
            set: day(0)
        },
        "it keeps the time it was due"
    );
    assert_eq!(next_due(&store).await, None, "nothing is waiting any more");
}

#[tokio::test]
async fn a_returned_conversation_leaves_the_top_when_archived_or_snoozed() {
    let (_dir, store) = store().await;
    let t = thread(1);
    let them = "them@example.test";
    put(&store, message(2, t, them, day(0), MailboxRole::Inbox)).await;
    put(&store, message(1, t, ME, day(0), MailboxRole::Sent)).await;
    remind_on(&store, t, remind(day(1), day(0)), day(0)).await;
    sweep(&store, day(1)).await.unwrap();
    assert_eq!(returned_at(&store, day(1)).await.len(), 1);

    // The Waiting place lists every reminder, a returned one too, of the accounts it is asked for.
    {
        let mut read = store.read().await.unwrap();
        assert_eq!(waiting(&mut read, &Filter::All, day(1)).await.len(), 1);
        let elsewhere = Filter::Account(account_id_from_uuid(uuid::Uuid::from_u128(0xa2)));
        assert_eq!(waiting(&mut read, &elsewhere, day(1)).await.len(), 0);
    }

    remind_on(&store, t, Op::SetSnooze(Snooze::Until(day(2))), day(1)).await;
    assert_eq!(returned_at(&store, day(1)).await.len(), 0, "snoozed away");
    assert_eq!(
        returned_at(&store, day(2)).await.len(),
        1,
        "and back with it"
    );

    remind_on(&store, t, Op::Archive, day(2)).await;
    assert_eq!(returned_at(&store, day(2)).await.len(), 0, "archived");
    assert_eq!(state(&store, t).await, FollowUp::Inactive, "answered");
}

/// A conversation archived while its reminder waited, and one that is only a message sent, come back
/// to the top of the inbox with no mail of theirs in it. Archiving clears each.
#[tokio::test]
async fn what_a_reminder_brought_back_is_cleared_by_archiving() {
    for first in [MailboxRole::Inbox, MailboxRole::Sent] {
        let (_dir, store) = store().await;
        let t = thread(1);
        put(&store, message(2, t, ME, day(0), first)).await;
        put(&store, message(1, t, ME, day(0), MailboxRole::Sent)).await;
        remind_on(&store, t, remind(day(1), day(0)), day(0)).await;
        if first == MailboxRole::Inbox {
            remind_on(&store, t, Op::Archive, day(0)).await;
        }
        sweep(&store, day(1)).await.unwrap();
        assert_eq!(returned_at(&store, day(1)).await.len(), 1, "{first:?}");
        remind_on(&store, t, Op::Archive, day(1)).await;
        assert_eq!(returned_at(&store, day(1)).await.len(), 0, "{first:?}");
        assert_eq!(state(&store, t).await, FollowUp::Inactive, "{first:?}");
    }
}

/// Undoing an archive brings back the reminder it ended, but not over one set since.
#[tokio::test]
async fn undoing_an_archive_keeps_a_reminder_set_since() {
    for newer in [None, Some(remind(day(9), day(1)))] {
        let (_dir, store) = store().await;
        let t = thread(1);
        let them = "them@example.test";
        put(&store, message(2, t, them, day(0), MailboxRole::Inbox)).await;
        put(&store, message(1, t, ME, day(0), MailboxRole::Sent)).await;
        remind_on(&store, t, remind(day(1), day(0)), day(0)).await;
        sweep(&store, day(1)).await.unwrap();
        let returned = state(&store, t).await;
        let on = mail_domain::On::Conversation(t);
        let delete = mail_logic::erase::Delete::ToTrash;
        let undo = crate::act::perform(&store, on, Op::Archive, delete, day(1))
            .await
            .unwrap();
        let expected = match newer {
            Some(newer) => {
                remind_on(&store, t, newer, day(1)).await;
                state(&store, t).await
            }
            None => returned,
        };
        crate::act::take_back(&store, &undo).await.unwrap();
        assert_eq!(state(&store, t).await, expected);
    }
}

/// Undoing a reminder stops it, though it came back meanwhile.
#[tokio::test]
async fn undoing_a_reminder_stops_it_once_it_has_come_back() {
    let (_dir, store) = store().await;
    let t = thread(1);
    put(&store, message(1, t, ME, day(0), MailboxRole::Sent)).await;
    let on = mail_domain::On::Conversation(t);
    let delete = mail_logic::erase::Delete::ToTrash;
    let undo = crate::act::perform(&store, on, remind(day(1), day(0)), delete, day(0))
        .await
        .unwrap();
    sweep(&store, day(1)).await.unwrap();
    crate::act::take_back(&store, &undo).await.unwrap();
    assert_eq!(state(&store, t).await, FollowUp::Inactive);
}

/// A draft queued to leave, as `crate::compose` leaves it.
async fn queued(store: &Store, in_reply_to: Option<MessageId>) -> Draft {
    let draft = mail_store::in_write!(store, |write| crate::compose::draft_new(
        &mut write,
        account(),
        &[],
        "Checking in",
        "Any news?",
        day(0),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    let draft = Draft {
        in_reply_to,
        state: SendState::Queued,
        ..draft
    };
    mail_store::in_write!(store, |write| crate::compose::save(&mut write, &draft)
        .await
        .unwrap());
    draft
}

fn raw_with_id(id: &str) -> Vec<u8> {
    format!(
        "From: {ME}\r\nTo: ada@example.test\r\nSubject: Checking in\r\n\
         Message-ID: <{id}>\r\nDate: Mon, 28 Sep 2026 12:00:00 +0000\r\n\r\nAny news?\r\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn a_new_message_s_reminder_joins_the_conversation_its_sent_copy_lands_in() {
    let (_dir, store) = store().await;
    let draft = queued(&store, None).await;
    after_queue(
        &store,
        &draft,
        &raw_with_id("Out.1@Example.test"),
        Some(day(3)),
        day(0),
    )
    .await
    .unwrap();
    assert_eq!(held_now(&store).await.len(), 1);
    assert_eq!(
        next_due(&store).await,
        None,
        "held, not yet waiting on a conversation"
    );

    // Not found yet: nothing moves.
    assert!(!sweep(&store, day(0)).await.unwrap().changed());

    // The Sent folder's copy arrives, under the id it was sent with.
    let t = thread(9);
    let mut copy = message(9, t, ME, day(0), MailboxRole::Sent);
    copy.rfc_message_id = mail_domain::RfcMessageId::parse("out.1@example.test");
    put(&store, copy).await;
    let swept = sweep(&store, day(0)).await.unwrap();
    assert_eq!(swept.attached, vec![t]);
    assert_eq!(state(&store, t).await, remind_state(day(3), day(0)));
    assert_eq!(held_now(&store).await, Vec::new(), "held no longer");

    // Sending it again without a reminder, or taking it back, lets a held one go.
    let again = queued(&store, None).await;
    after_queue(
        &store,
        &again,
        &raw_with_id("out.2@example.test"),
        Some(day(3)),
        day(0),
    )
    .await
    .unwrap();
    assert_eq!(held_now(&store).await.len(), 1);
    after_queue(
        &store,
        &again,
        &raw_with_id("out.2@example.test"),
        None,
        day(0),
    )
    .await
    .unwrap();
    assert_eq!(held_now(&store).await, Vec::new());
    after_queue(
        &store,
        &again,
        &raw_with_id("out.2@example.test"),
        Some(day(3)),
        day(0),
    )
    .await
    .unwrap();
    mail_store::in_write!(store, |write| crate::compose::unsend(
        &mut write,
        again.id,
        day(0)
    )
    .await
    .unwrap());
    assert_eq!(
        held_now(&store).await,
        Vec::new(),
        "Undo send takes the reminder back too"
    );
}

#[tokio::test]
async fn a_reply_s_reminder_joins_its_conversation_once_the_outbox_has_sent_it() {
    let (_dir, store) = store().await;
    let t = thread(1);
    let theirs = message(1, t, "ada@example.test", day(-1), MailboxRole::Inbox);
    put(&store, theirs.clone()).await;
    let draft = queued(&store, Some(theirs.id)).await;
    after_queue(
        &store,
        &draft,
        &raw_with_id("reply.1@example.test"),
        Some(day(3)),
        day(0),
    )
    .await
    .unwrap();
    assert_eq!(held_now(&store).await[0].thread, Some(t));

    assert!(
        !sweep(&store, day(0)).await.unwrap().changed(),
        "still in the outbox, where Undo can take it back"
    );
    let mut write = store.write().await.unwrap();
    mail_store::draft::set_state(
        &mut write,
        draft.id,
        &SendState::Sent {
            at: day(0),
            message: None,
        },
        day(0),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    let swept = sweep(&store, day(0)).await.unwrap();
    assert_eq!(swept.attached, vec![t]);
    assert_eq!(state(&store, t).await, remind_state(day(3), day(0)));
    // Their earlier mail is what the user answered: it is not a reply to the reminder.
    assert!(swept.cleared.is_empty());
}

#[tokio::test]
async fn a_held_reminder_whose_message_never_comes_back_is_let_go_a_week_after_its_time() {
    let (_dir, store) = store().await;
    let draft = queued(&store, None).await;
    after_queue(
        &store,
        &draft,
        &raw_with_id("lost@example.test"),
        Some(day(1)),
        day(0),
    )
    .await
    .unwrap();
    sweep(&store, day(7)).await.unwrap();
    assert_eq!(
        held_now(&store).await.len(),
        1,
        "six days late, still looked for"
    );
    sweep(&store, day(8)).await.unwrap();
    assert_eq!(held_now(&store).await, Vec::new());
}

#[tokio::test]
async fn a_pop3_message_s_reminder_joins_the_copy_kept_when_it_was_sent() {
    // POP3 has no Sent folder for the copy to come back from. The outbox keeps one as it sends
    // (`crate::runtime::assemble::sent`), and that copy is what the held reminder finds: the
    // reminder goes on at once rather than waiting a week to be let go.
    let (_dir, store) = store().await;
    let draft = queued(&store, None).await;
    let raw = raw_with_id("pop.1@example.test");
    after_queue(&store, &draft, &raw, Some(day(3)), day(0))
        .await
        .unwrap();

    let mut write = store.write().await.unwrap();
    let copy = crate::runtime::assemble::sent(&mut write, account(), raw, day(0))
        .await
        .unwrap()
        .expect("the copy is kept");
    write.commit().await.unwrap();
    let t = {
        let mut read = store.read().await.unwrap();
        crate::read::message(&mut read, copy)
            .await
            .unwrap()
            .unwrap()
            .thread
    };
    let swept = sweep(&store, day(0)).await.unwrap();
    assert_eq!(swept.attached, vec![t]);
    assert_eq!(state(&store, t).await, remind_state(day(3), day(0)));
    assert_eq!(held_now(&store).await, Vec::new(), "held no longer");
}
