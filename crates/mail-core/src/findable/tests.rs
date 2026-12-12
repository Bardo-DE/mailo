//! Findable things read from a scratch store: which conversations are kept, how many, and how each
//! is worded.

use super::*;
use crate::support_tests::account;
use mail_domain::{
    Body, Change, ChangeId, Message, MessageId, MessageKey, Patch, ReadState, Star, ThreadId,
};
use mail_store::Store;
use mail_store::contact::{self, Origin};

fn at(minute: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + minute * 60).expect("a time")
}

fn person(name: &str, email: &str) -> Address {
    Address {
        name: (!name.is_empty()).then(|| name.to_owned()),
        email: email.parse().unwrap(),
    }
}

/// Message `n` of conversation `thread`, from `from` to the person, in `mailbox`.
fn message(n: u128, thread: u128, subject: &str, from: Address, mailbox: MailboxRole) -> Message {
    Message {
        id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n)),
        thread: ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + thread)),
        account: account(),
        key: MessageKey::Rfc(
            mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
        ),
        date: at(n as i64),
        from: Some(from),
        reply_to: vec![],
        to: vec![person("", "me@example.test")],
        cc: vec![],
        bcc: vec![],
        subject: subject.to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    }
}

async fn store_of(messages: Vec<Message>) -> (tempfile::TempDir, Store) {
    let (dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), "me@example.test").await;
    let changes = messages
        .into_iter()
        .map(|m| Change::MessageUpsert(Box::new(m)))
        .collect();
    let mut write = store.write().await.expect("a write");
    crate::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes,
        },
        jiff::Timestamp::now(),
    )
    .await
    .expect("the messages");
    write.commit().await.expect("commit");
    (dir, store)
}

fn ada() -> Address {
    person("Ada Lovelace", "ada@example.test")
}

fn titles(found: &[Findable]) -> Vec<&str> {
    found.iter().map(|f| f.title.as_str()).collect()
}

#[tokio::test]
async fn a_conversation_only_in_trash_or_spam_is_left_out() {
    let (_dir, store) = store_of(vec![
        message(1, 1, "In the inbox", ada(), MailboxRole::Inbox),
        message(2, 2, "Only in the trash", ada(), MailboxRole::Trash),
        message(3, 3, "Only in spam", ada(), MailboxRole::Spam),
        message(4, 4, "Trash and spam", ada(), MailboxRole::Trash),
        message(5, 4, "Trash and spam", ada(), MailboxRole::Spam),
        message(6, 5, "Trash and the inbox", ada(), MailboxRole::Trash),
        message(7, 5, "Trash and the inbox", ada(), MailboxRole::Inbox),
        message(8, 6, "Archived", ada(), MailboxRole::Archive),
    ])
    .await;
    let mut read = store.read().await.expect("a read");
    let own = own_addresses(&mut read).await.expect("own");
    let found = conversations(&mut read, &own, CONVERSATIONS, at(100))
        .await
        .expect("read");
    assert_eq!(
        titles(&found),
        ["Archived", "Trash and the inbox", "In the inbox"]
    );
}

#[tokio::test]
async fn the_bound_keeps_the_newest_across_pages() {
    let all = (1..=1_203)
        .map(|n| message(n, n, &format!("Note {n}"), ada(), MailboxRole::Inbox))
        .collect();
    let (_dir, store) = store_of(all).await;
    let mut read = store.read().await.expect("a read");
    let own = own_addresses(&mut read).await.expect("own");
    let found = conversations(&mut read, &own, 1_001, at(2_000))
        .await
        .expect("read");
    assert_eq!(found.len(), 1_001);
    assert_eq!(found[0].title, "Note 1203");
    assert_eq!(found[1_000].title, "Note 203");
    let few = conversations(&mut read, &own, 3, at(2_000))
        .await
        .expect("read");
    assert_eq!(titles(&few), ["Note 1203", "Note 1202", "Note 1201"]);
}

#[tokio::test]
async fn a_conversation_is_its_subject_its_other_people_and_their_words() {
    let mut first = message(1, 1, "", ada(), MailboxRole::Inbox);
    first.cc = vec![person("Grace Hopper", "grace@example.test")];
    let reply = message(
        2,
        1,
        "Re:",
        person("", "linus@example.test"),
        MailboxRole::Inbox,
    );
    let (_dir, store) = store_of(vec![first, reply]).await;
    let mut snapshot = store.read().await.expect("a read");
    let found = read(&mut snapshot, at(100)).await.expect("read");
    let thread = ThreadId::from_uuid(uuid::Uuid::from_u128(0x7001));
    let conversation = &found[&(Kind::Conversation, thread.to_string())];
    // The subject of the oldest message, which had none.
    assert_eq!(conversation.title, mail_domain::NO_SUBJECT);
    assert_eq!(
        conversation.subtitle,
        "linus@example.test, Ada Lovelace, Grace Hopper"
    );
    assert_eq!(
        conversation.keywords,
        [
            "linus@example.test",
            "ada@example.test",
            "Ada Lovelace",
            "grace@example.test",
            "Grace Hopper"
        ]
    );
    assert_eq!(conversation.updated, at(2));
    assert!(
        !conversation
            .keywords
            .iter()
            .any(|word| word.contains("me@example.test")),
        "the person's own address finds every conversation, so it finds none"
    );
}

#[tokio::test]
async fn a_contact_is_its_name_or_address_and_the_book_adds_its_other_words() {
    let (_dir, store) = store_of(Vec::new()).await;
    let url = "https://dav.example.test/book/";
    let href = format!("{url}ada.vcf");
    let mut write = store.write().await.expect("a write");
    contact::put(
        &mut write,
        "ada@example.test",
        Some("Ada Lovelace"),
        &Origin::Manual,
    )
    .await
    .expect("ada");
    contact::put(&mut write, "grace@example.test", None, &Origin::Manual)
        .await
        .expect("grace");
    contact::put_book(
        &mut write,
        &contact::AddressBook {
            url: url.to_owned(),
            ..Default::default()
        },
    )
    .await
    .expect("the book");
    contact::put_card(
        &mut write,
        &contact::Card {
            id: contact::CardId(href.clone()),
            name: "Ada Lovelace".to_owned(),
            addresses: vec![
                "ada@example.test".to_owned(),
                "ada@work.example.test".to_owned(),
            ],
            vcard: "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Ada Lovelace\r\nEMAIL:ada@example.test\r\n\
                    EMAIL:ada@work.example.test\r\nORG:Analytical Engines\r\nEND:VCARD\r\n"
                .to_owned(),
            uid: None,
            etag: Some("1".to_owned()),
            home: contact::Home::Book {
                url: url.to_owned(),
                href,
                edit: contact::Edit::Synced,
            },
        },
    )
    .await
    .expect("the card");
    write.commit().await.expect("commit");
    let mut read = store.read().await.expect("a read");
    let found = contacts(&mut read, CONTACTS).await.expect("read");
    let ada = found
        .iter()
        .find(|c| c.key == "ada@example.test")
        .expect("ada");
    assert_eq!(
        (ada.title.as_str(), ada.subtitle.as_str()),
        ("Ada Lovelace", "ada@example.test")
    );
    assert_eq!(
        ada.keywords,
        ["ada@work.example.test", "Analytical Engines"]
    );
    let grace = found
        .iter()
        .find(|c| c.key == "grace@example.test")
        .expect("grace");
    assert_eq!(grace.title, "grace@example.test");
    assert!(grace.keywords.is_empty());
    assert_eq!(contacts(&mut read, 1).await.expect("read").len(), 1);
}

#[tokio::test]
async fn changes_are_what_is_new_or_different_and_what_is_gone() {
    let (_dir, store) = store_of(vec![
        message(1, 1, "Lunch", ada(), MailboxRole::Inbox),
        message(2, 2, "Report", ada(), MailboxRole::Inbox),
    ])
    .await;
    let mut snapshot = store.read().await.expect("a read");
    let before = read(&mut snapshot, at(100)).await.expect("read");
    assert_eq!(changes(&before, &before), Changes::default());
    let mut after = before.clone();
    let lunch = (
        Kind::Conversation,
        ThreadId::from_uuid(uuid::Uuid::from_u128(0x7001)).to_string(),
    );
    let report = (
        Kind::Conversation,
        ThreadId::from_uuid(uuid::Uuid::from_u128(0x7002)).to_string(),
    );
    after.remove(&lunch);
    after.get_mut(&report).expect("report").title = "Report, again".to_owned();
    let moved = changes(&before, &after);
    assert_eq!(titles(&moved.upserts), ["Report, again"]);
    assert_eq!(moved.removals, [lunch]);
}
