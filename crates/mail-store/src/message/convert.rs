//! The message as the domain has it and as the store keeps it.
//!
//! The two carry the same message in different shapes: the store's [`Record`] holds a part's
//! media type as the text the sender wrote, a body as [`Body`] and a part's place as [`Content`];
//! the domain's [`Message`] holds a parsed media type, a [`mail_domain::Body`] and a
//! [`PartContent`]. What the store decides itself ([`Stored::size`], [`Stored::server_size`],
//! [`Stored::stored_at`]) has no place in a [`Message`] and is dropped going up.

use mail_domain::{Attachment, Message, PartContent, media_type};

use super::{Body, Content, Part, Record, Stored};

impl From<Stored> for Message {
    /// The message of a stored one, without the size and time the store keeps beside it.
    fn from(stored: Stored) -> Self {
        stored.record.into()
    }
}

impl From<Record> for Message {
    /// The message a record is.
    ///
    /// A part's media type is read by [`media_type::parse`], so one that names no type reads as
    /// `application/octet-stream`, and a part with no name has the empty one. A record whose
    /// media types are lowercase and well formed and whose parts all have a name comes back
    /// from [`Record::from`] equal.
    fn from(record: Record) -> Self {
        Message {
            id: record.id,
            thread: record.thread,
            account: record.account,
            key: record.key,
            date: record.date,
            from: record.from,
            reply_to: record.reply_to,
            to: record.to,
            cc: record.cc,
            bcc: record.bcc,
            subject: record.subject,
            in_reply_to: record.in_reply_to,
            references: record.references,
            rfc_message_id: record.rfc_message_id,
            read: record.read,
            star: record.star,
            flag: record.flag,
            marks: record.marks,
            mailbox: record.role,
            labels: record.labels,
            body: record.body.into(),
            attachments: record.parts.into_iter().map(Attachment::from).collect(),
        }
    }
}

impl From<&Message> for Record {
    /// What is written for a message. A part with no name is written with none, so the empty
    /// name and no name are one.
    fn from(message: &Message) -> Self {
        Record {
            id: message.id,
            thread: message.thread,
            account: message.account.clone(),
            key: message.key.clone(),
            rfc_message_id: message.rfc_message_id.clone(),
            in_reply_to: message.in_reply_to.clone(),
            references: message.references.clone(),
            date: message.date,
            subject: message.subject.clone(),
            from: message.from.clone(),
            reply_to: message.reply_to.clone(),
            to: message.to.clone(),
            cc: message.cc.clone(),
            bcc: message.bcc.clone(),
            read: message.read,
            star: message.star,
            flag: message.flag,
            marks: message.marks,
            role: message.mailbox,
            labels: message.labels.clone(),
            body: (&message.body).into(),
            parts: message.attachments.iter().map(Part::from).collect(),
        }
    }
}

impl From<Body> for mail_domain::Body {
    fn from(body: Body) -> Self {
        match body {
            Body::Headers => mail_domain::Body::Absent,
            Body::Whole { raw, text } => mail_domain::Body::Present { text, raw },
        }
    }
}

impl From<&mail_domain::Body> for Body {
    fn from(body: &mail_domain::Body) -> Self {
        match body {
            mail_domain::Body::Absent => Body::Headers,
            mail_domain::Body::Present { text, raw } => Body::Whole {
                raw: *raw,
                text: text.clone(),
            },
        }
    }
}

impl From<Part> for Attachment {
    /// The attachment a part is: its media type read by [`media_type::parse`], and no name as
    /// the empty one.
    fn from(part: Part) -> Self {
        Attachment {
            // No name is the empty one.
            name: part.name.unwrap_or_default(),
            mime: media_type::parse(&part.mime),
            size: part.size,
            content: part.content.into(),
            inline: part.inline,
        }
    }
}

impl From<&Attachment> for Part {
    /// The part an attachment is written as: the empty name as no name.
    fn from(attachment: &Attachment) -> Self {
        Part {
            name: Some(attachment.name.clone()).filter(|name| !name.is_empty()),
            mime: attachment.mime.to_string(),
            size: attachment.size,
            inline: attachment.inline.clone(),
            content: (&attachment.content).into(),
        }
    }
}

impl From<Content> for PartContent {
    fn from(content: Content) -> Self {
        match content {
            Content::Held(blob) => PartContent::Held(blob),
            Content::InRaw(index) => PartContent::Inside { index },
            Content::Remote(section) => PartContent::Remote { section },
        }
    }
}

impl From<&PartContent> for Content {
    fn from(content: &PartContent) -> Self {
        match content {
            PartContent::Held(blob) => Content::Held(*blob),
            PartContent::Inside { index } => Content::InRaw(*index),
            PartContent::Remote { section } => Content::Remote(section.clone()),
        }
    }
}
