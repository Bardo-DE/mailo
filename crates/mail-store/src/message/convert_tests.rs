use jiff::Timestamp;
use mail_domain::{ContentId, Hue, Inline, MailboxRole, Message, ReadState, Section, Star};

use super::*;
use crate::fixture::{at, hash, id, person, record};

/// A message with every field that is not a default set, a whole body and one part of each kind.
fn full() -> Record {
    let section: Section = "1.2".parse().unwrap();
    Record {
        in_reply_to: Some(crate::fixture::rfc("parent@example.test")),
        references: vec![
            crate::fixture::rfc("root@example.test"),
            crate::fixture::rfc("parent@example.test"),
        ],
        reply_to: vec![person("list@example.test")],
        cc: vec![person("carbon@example.test")],
        bcc: vec![person("blind@example.test")],
        read: ReadState::Read,
        star: Star::Starred,
        flag: Hue::Blue,
        role: MailboxRole::Archive,
        body: Body::Whole {
            raw: hash(1),
            text: Some("hello".to_owned()),
        },
        parts: vec![
            Part {
                name: Some("notes.txt".to_owned()),
                mime: "text/plain".to_owned(),
                size: 5,
                inline: Inline::Attached,
                content: Content::Held(hash(2)),
            },
            Part {
                name: Some("logo.png".to_owned()),
                mime: "image/png".to_owned(),
                size: 4,
                inline: Inline::Embedded {
                    cid: ContentId::parse("<logo@example.test>").unwrap(),
                },
                content: Content::InRaw(3),
            },
            Part {
                name: Some("big.zip".to_owned()),
                mime: "application/zip".to_owned(),
                size: 1_000_000,
                inline: Inline::Attached,
                content: Content::Remote(section),
            },
        ],
        ..record(&id("ada"), mail_domain::ThreadId::generate(), 7)
    }
}

#[test]
fn a_record_reads_as_a_message_and_writes_back_equal() {
    let record = full();
    let message = Message::from(record.clone());
    assert_eq!(message.mailbox, MailboxRole::Archive);
    assert_eq!(message.attachments.len(), 3);
    assert_eq!(Record::from(&message), record);
}

#[test]
fn a_message_writes_as_a_record_and_reads_back_equal() {
    let message = Message::from(full());
    assert_eq!(Message::from(Record::from(&message)), message);
}

#[test]
fn a_message_held_by_its_headers_has_no_body() {
    let record = record(&id("ada"), mail_domain::ThreadId::generate(), 1);
    let message = Message::from(record.clone());
    assert_eq!(message.body, mail_domain::Body::Absent);
    assert_eq!(Record::from(&message), record);
}

#[test]
fn what_the_store_keeps_beside_a_message_is_left_out() {
    let record = full();
    let stored = Stored {
        record: record.clone(),
        size: 99,
        server_size: Some(100),
        stored_at: Timestamp::UNIX_EPOCH,
    };
    assert_eq!(Message::from(stored), Message::from(record));
}

#[test]
fn a_part_with_no_name_is_the_empty_name_and_back() {
    let part = Part {
        name: None,
        ..full().parts.remove(0)
    };
    let attachment = mail_domain::Attachment::from(part.clone());
    assert_eq!(attachment.name, "");
    assert_eq!(Part::from(&attachment), part);
}

#[test]
fn a_media_type_that_is_none_reads_as_octet_stream() {
    let part = Part {
        mime: "nonsense".to_owned(),
        ..full().parts.remove(0)
    };
    let attachment = mail_domain::Attachment::from(part);
    assert_eq!(
        attachment.mime,
        mail_domain::media_type::parse("application/octet-stream")
    );
    assert_eq!(Part::from(&attachment).mime, "application/octet-stream");
}

#[test]
fn the_time_is_not_touched() {
    assert_eq!(Message::from(full()).date, at(7_000));
}
