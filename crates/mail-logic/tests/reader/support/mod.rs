//! What the tests of `mail_logic::reader` share, declared once: the walkers the block tests read a
//! document with, and the message a printed page starts from.

pub mod block;

use jiff::Timestamp;
use mail_domain::id::new_account_id;
use mail_domain::{
    Address, BlobHash, Body, MailboxRole, Message, MessageId, MessageKey, ReadState, Star, ThreadId,
};
pub fn addr(name: Option<&str>, email: &str) -> Address {
    Address {
        name: name.map(str::to_owned),
        email: email.parse().unwrap(),
    }
}

/// Sunday 2026-03-15, 12:00 UTC: when a draft was last edited and its parent arrived.
pub fn at() -> Timestamp {
    jiff::civil::date(2026, 3, 15)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

/// The message a reply answers: "Lunch" from Ada, with these `references` and Message-ID.
pub fn parent(references: Vec<String>, rfc_message_id: Option<&str>) -> Message {
    Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: new_account_id(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("parent@example.test").unwrap()),
        date: at(),
        from: Some(addr(Some("Ada"), "ada@example.test")),
        reply_to: Vec::new(),
        to: vec![addr(None, "me@example.test")],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: "Lunch".to_owned(),
        in_reply_to: mail_domain::RfcMessageId::parse("mid@example.test"),
        references: references
            .iter()
            .map(|id| mail_domain::RfcMessageId::parse(id).unwrap())
            .collect(),
        rfc_message_id: rfc_message_id.map(|id| mail_domain::RfcMessageId::parse(id).unwrap()),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: Vec::new(),
        body: Body::Present {
            text: Some("original".to_owned()),
            raw: BlobHash::of(b"raw message"),
        },
        attachments: Vec::new(),
    }
}
