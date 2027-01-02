//! What the tests of `mail_domain::mime` share, declared once: the draft, sender and parent a built
//! message starts from.

use jiff::Timestamp;
use mail_domain::id::new_account_id;
use mail_domain::{
    Address, BlobHash, Body, Draft, DraftId, Identity, IdentityId, MailboxRole, Message, MessageId,
    MessageKey, ReadState, ReceiptRequest, RfcMessageId, SendState, Star, ThreadId,
};

/// What `raw`'s `Disposition-Notification-To` asks for: parsed once, read under the library's own
/// limits, as the program reads it.
pub fn receipt_request(raw: &[u8]) -> Option<email_headers::ReceiptRequest> {
    let message = mail_parser::MessageParser::default().parse(raw)?;
    email_headers::ReceiptRequest::from_message(message.root(), &email_headers::Limits::default())
}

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

/// The default identity, sending as `name <email>`.
pub fn sender(name: Option<&str>, email: &str) -> Identity {
    Identity {
        from: addr(name, email),
        ..mail_domain::testing::identity()
    }
}

/// A plain draft to Bea, "hello" and "hi", edited at [`at`].
pub fn draft() -> Draft {
    Draft {
        id: DraftId::generate(),
        account: new_account_id(),
        identity: IdentityId::generate(),
        to: vec![addr(Some("Bea"), "bea@example.test")],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: "hello".to_owned(),
        in_reply_to: None,
        forward_of: None,
        text: "hi\r\n".to_owned(),
        html: None,
        attachments: Vec::new(),
        receipt: ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        priority: mail_domain::Priority::Normal,
        delivery: mail_domain::DeliveryReport::Unrequested,
        original: None,
        automatic: false,
        state: SendState::Editing,
        updated: at(),
    }
}

/// The message a reply answers: "Lunch" from Ada, with these `references` and Message-ID.
pub fn parent(references: Vec<String>, rfc_message_id: Option<&str>) -> Message {
    Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: new_account_id(),
        key: MessageKey::Rfc(RfcMessageId::parse("parent@example.test").unwrap()),
        date: at(),
        from: Some(addr(Some("Ada"), "ada@example.test")),
        reply_to: Vec::new(),
        to: vec![addr(None, "me@example.test")],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: "Lunch".to_owned(),
        in_reply_to: RfcMessageId::parse("mid@example.test"),
        references: references
            .iter()
            .map(|id| RfcMessageId::parse(id).unwrap())
            .collect(),
        rfc_message_id: rfc_message_id.map(|id| RfcMessageId::parse(id).unwrap()),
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

/// The addresses of `list`, in order.
pub fn emails(list: &[Address]) -> Vec<&str> {
    list.iter().map(|addr| addr.email.as_str()).collect()
}
