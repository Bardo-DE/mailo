//! Calendar invitations in mail (iMIP, RFC 6047): finding the calendar object a message carries,
//! and building the message that answers one.
//!
//! What the calendar object *says* is `mail_domain::pim`'s business; this module only knows where it
//! sits in a message and how an answer is wrapped. Nothing here decides to answer.

use crate::mime::MimeError;
use crate::mime::build::Posting;
use crate::{Address, DraftId};
use jiff::Timestamp;
use mail_builder::MessageBuilder;
use mail_builder::headers::content_type::ContentType;
use mail_builder::mime::{BodyPart, MimePart};
use mail_parser::{HeaderName, MessageParser, MessagePart};

/// The calendar object a message carries.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CalendarPart {
    /// The part's `method` parameter (RFC 6047 §2.4), as written. The object's own `METHOD` is
    /// the one to believe; this is what a program that only read the MIME headers would see.
    pub method: Option<String>,
    /// The object, decoded to text.
    pub text: String,
}

/// The calendar object in `raw`, when it carries one.
///
/// The first `text/calendar` part wins, wherever it sits — an iMIP message puts it in a
/// `multipart/alternative` beside a text part a person reads. Failing one, the first
/// `application/ics` part, or attachment named `*.ics`, which is how some programs attach an
/// event rather than send one. A message forwarded inside this one is not looked into: an
/// invitation someone forwarded is theirs, not the reader's to answer.
pub fn calendar_part(raw: &[u8]) -> Option<CalendarPart> {
    let message = MessageParser::default().parse(raw)?;
    let mut fallback = None;
    for part in message.root().parts() {
        if part.is_multipart() || part.is_message() {
            continue;
        }
        let (top, sub) = part
            .content_type()
            .map_or(("", ""), |ct| (ct.ctype(), ct.subtype().unwrap_or("")));
        let is = |t: &str, s: &str| top.eq_ignore_ascii_case(t) && sub.eq_ignore_ascii_case(s);
        let named_ics = part
            .attachment_name()
            .is_some_and(|name| name.trim().to_ascii_lowercase().ends_with(".ics"));
        if is("text", "calendar") {
            return Some(read_part(part));
        }
        if fallback.is_none() && (is("application", "ics") || named_ics) {
            fallback = Some(read_part(part));
        }
    }
    fallback
}

fn read_part(part: MessagePart<'_>) -> CalendarPart {
    let method = part
        .content_type()
        .and_then(|ct| ct.attribute("method"))
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty());
    // A text part is decoded from its `charset` by the parser; any other is an attachment, and
    // iCalendar's charset is UTF-8 (RFC 5545 §3.1.4).
    let text = part.text().map_or_else(
        || {
            let bytes = part.decoded();
            let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
            String::from_utf8_lossy(bytes).into_owned()
        },
        |text| text.into_owned(),
    );
    CalendarPart { method, text }
}

/// What [`calendar_reply`] needs besides the invitation it answers.
#[derive(Debug, Clone, Copy)]
pub struct CalendarReply<'a> {
    /// The attendee answering: `From`, and the envelope sender.
    pub from: &'a Address,
    /// The organiser.
    pub to: &'a Address,
    /// "Accepted: Weekly sync", as calendars title an answer.
    pub subject: &'a str,
    /// What a person reading the answer in a mail program sees.
    pub text: &'a str,
    /// The calendar object, whose `METHOD` is `method`.
    pub calendar: &'a str,
    /// The part's `method` parameter: `REPLY` for an answer, `COUNTER` for a proposed time.
    pub method: &'a str,
    /// Names the message. Its `Message-ID` and MIME boundary are derived from it, so the same
    /// inputs build the same bytes.
    pub id: DraftId,
    pub at: Timestamp,
}

/// The message answering the invitation in `original`: a `multipart/alternative` of the text
/// and a `text/calendar; method=REPLY` (or `COUNTER`) part (RFC 6047 §2.4), to the organiser
/// alone, in reply to the invitation's message.
pub fn calendar_reply(original: &[u8], reply: &CalendarReply<'_>) -> Result<Posting, MimeError> {
    let to = crate::mime::build::mailbox(&reply.to.email);
    if !to.contains('@') {
        return Err(MimeError::NoRecipients);
    }
    // Only the header block is read from here on.
    let original = crate::mime::parse::repaired(original);
    let parent = MessageParser::default()
        .parse_headers(&original)
        .and_then(|message| {
            crate::mime::parse::ids(message.root().headers(), HeaderName::MessageId).next()
        })
        .map(|id| id.to_string());

    let message_id = crate::mime::build::id_at(reply.id, reply.from);
    let calendar = ContentType::new("text/calendar")
        .attribute("method", reply.method)
        .attribute("charset", "UTF-8");
    let parts = vec![
        MimePart::new("text/plain", reply.text.to_owned()),
        MimePart::new(calendar, BodyPart::Text(reply.calendar.to_owned().into())),
    ];
    let alternative = ContentType::new("multipart/alternative")
        .attribute("boundary", format!("imip-{}", reply.id));

    let mut builder = MessageBuilder::new()
        .from(crate::mime::build::mail_addr(reply.from))
        .to(crate::mime::build::mail_addr(reply.to))
        .subject(one_line(reply.subject))
        .date(reply.at.as_second())
        .message_id(message_id);
    if let Some(parent) = parent {
        builder = builder.in_reply_to(parent.clone()).references(parent);
    }
    let bytes = builder
        .body(MimePart::new(alternative, parts))
        .write_to_vec()
        .map_err(|err| MimeError::Unparseable(err.to_string()))?;
    Ok(Posting {
        mail_from: crate::mime::build::mailbox(&reply.from.email),
        rcpt_to: vec![to],
        message: bytes,
        // A receipt or a meeting answer is about another message: a report on its own delivery
        // is not something the person asked for.
        delivery: crate::DeliveryReport::Unrequested,
    })
}

/// A subject taken from an invitation's title: its first line, so a title with a line break in
/// it cannot start a header of its own.
fn one_line(value: &str) -> String {
    value.chars().take_while(|c| !c.is_control()).collect()
}
