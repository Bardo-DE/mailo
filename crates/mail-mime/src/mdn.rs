//! The report that answers a read receipt's request (RFC 8098). Whether a message asks for one is
//! `email_headers::ReceiptRequest`'s.
//!
//! It reads the original's raw bytes, never a stored [`mail_domain::Message`]: the headers that
//! matter here (`Disposition-Notification-To`, `Return-Path`, `Original-Recipient`) are not
//! fields of the domain message, and adding three columns to every stored message to answer a
//! question asked of a handful is the wrong trade.
//!
//! Nothing here decides to send. [`receipt`] builds bytes when asked; the asking is the user's.

use crate::MimeError;
use crate::build::Posting;
use email_headers::ReceiptRequest;
use jiff::Timestamp;
use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address as MailAddress;
use mail_builder::headers::raw::Raw;
use mail_builder::mime::{BodyPart, MimePart};
use mail_domain::{Address, DraftId, Identity};
use mail_parser::{HeaderName, Message, MessageParser};
use std::fmt::Write as _;

/// Whether to carry the original's headers in the receipt's third part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginalHeaders {
    /// A `text/rfc822-headers` part with the fields the original's *author* wrote — `From`,
    /// `To`, `Cc`, `Subject`, `Date`, `Message-ID`, `In-Reply-To`, `References`. Not the
    /// `Received` trail or anything a server added: those describe the reader's own mail
    /// system, and a receipt is not the place to hand that to a stranger.
    Included,
    /// Two parts only.
    Omitted,
}

/// What [`receipt`] needs besides the original.
#[derive(Debug, Clone, Copy)]
pub struct Reporting<'a> {
    /// Who displayed the message: `From` of the receipt, and its `Final-Recipient`.
    pub reader: &'a Identity,
    /// `Reporting-UA`, e.g. `"mailo; mailo 0.1.0"`.
    pub agent: &'a str,
    /// Names the receipt. Its `Message-ID` and MIME boundary are derived from it, so the same
    /// inputs build the same bytes.
    pub id: DraftId,
    /// When the receipt was written.
    pub at: Timestamp,
    pub headers: OriginalHeaders,
    /// The receipt's prose. This crate writes no sentence a person reads; the caller words it.
    pub words: Words,
}

/// The sentences of a receipt, worded by the caller.
#[derive(Debug, Clone, Copy)]
pub struct Words {
    /// What the `Subject` opens with, before the original's: `"Read: "`.
    pub subject_prefix: &'static str,
    /// The part a person reads. It should say what a receipt means and, as plainly, what it
    /// does not: that the message was displayed, not that it was read or agreed with.
    ///
    /// Broken into short lines by hand with `\r\n`, so an ordinary receipt stays 7-bit text
    /// rather than quoted-printable that a person reading the source has to decode.
    pub body: fn(&Human<'_>) -> String,
}

/// What the receipt's prose may say about the message it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Human<'a> {
    /// The address that displayed the message.
    pub reader: &'a str,
    /// The original's subject, trimmed. Empty when it had none.
    pub subject: &'a str,
    /// The original's `Date` in RFC 5322 form, when it had a valid one.
    pub date: Option<String>,
}

/// The receipt for `original`, ready to queue: RFC 8098 `multipart/report;
/// report-type=disposition-notification`, disposition `manual-action/MDN-sent-manually;
/// displayed`.
///
/// Addressed to the original's `Disposition-Notification-To`; [`MimeError::MissingHeader`]
/// when it has none (or names more than `email_headers::Limits::max_notify_to`), or is itself a
/// receipt.
///
/// `MAIL FROM` is the reader's own address, where RFC 8098 §3 asks for the null path `<>`.
/// This goes through the account's submission server like any other message, and submission
/// servers bind the envelope sender to the signed-in user (RFC 6409 §6.1) and refuse or rewrite
/// a null one. What the null path prevents — a bounce of the receipt — reaches only the reader.
pub fn receipt(original: &[u8], reporting: &Reporting<'_>) -> Result<Posting, MimeError> {
    let ask = ReceiptRequest::from_message(original)
        .ok_or(MimeError::MissingHeader("Disposition-Notification-To"))?;
    let notify_to: Vec<Address> = ask
        .notify_to
        .iter()
        .filter_map(|mailbox| {
            Some(Address {
                name: mailbox.name.clone(),
                email: mailbox.address.parse().ok()?,
            })
        })
        .collect();
    // Only the header block is read from here on, so only it is decoded (a receipt is a few
    // fields, not a copy of the message).
    let head = email_headers::header::split_head(original).0;
    let decoded = email_headers::decode_headers(head);
    let original = decoded.as_deref().unwrap_or(head);
    let message = headers_parser()
        .parse_headers(original)
        .ok_or_else(|| MimeError::Unparseable("no RFC 5322 header was found".to_owned()))?;

    let reader = &reporting.reader.from;
    let original_id = crate::parse::ids(&message, HeaderName::MessageId)
        .next()
        .map(|id| id.to_string());
    let subject = message.subject().unwrap_or("").trim();
    let domain = Some(reader.email.domain())
        .filter(|domain| email_headers::is_domain(domain))
        .unwrap_or("localhost");
    let id = format!("{}@{domain}", reporting.id).to_ascii_lowercase();

    let mut parts = vec![
        MimePart::new(
            "text/plain",
            (reporting.words.body)(&Human {
                reader: &reader.email,
                subject,
                date: message
                    .date()
                    .filter(|date| date.is_valid())
                    .map(|date| date.to_rfc822()),
            }),
        ),
        MimePart::new(
            "message/disposition-notification",
            BodyPart::Binary(
                notification(reporting, &message, original_id.as_deref())
                    .into_bytes()
                    .into(),
            ),
        )
        .transfer_encoding("7bit"),
    ];
    if reporting.headers == OriginalHeaders::Included {
        parts.push(original_headers(original, &message));
    }

    let rcpt_to: Vec<String> = notify_to
        .iter()
        .map(|addr| crate::build::mailbox(&addr.email))
        .filter(|email| !email.is_empty())
        .collect();
    if rcpt_to.is_empty() {
        return Err(MimeError::NoRecipients);
    }

    let mut builder = MessageBuilder::new()
        .from(crate::build::mail_addr(reader))
        .to(MailAddress::new_list(
            notify_to.iter().map(crate::build::mail_addr).collect(),
        ))
        .subject(format!("{}{subject}", reporting.words.subject_prefix))
        .date(reporting.at.as_second())
        .message_id(id)
        // RFC 3834: generated in answer to a message rather than written as one. Keeps a
        // vacation responder from answering the receipt.
        .header("Auto-Submitted", Raw::new("auto-replied"));
    if let Some(parent) = &original_id {
        builder = builder
            .in_reply_to(parent.clone())
            .references(parent.clone());
    }
    let report = mail_builder::headers::content_type::ContentType::new("multipart/report")
        .attribute("report-type", "disposition-notification")
        .attribute("boundary", format!("mdn-{}", reporting.id));
    let bytes = builder
        .body(MimePart::new(report, parts))
        .write_to_vec()
        .map_err(|err| MimeError::Unparseable(err.to_string()))?;

    Ok(Posting {
        mail_from: crate::build::mailbox(&reader.email),
        rcpt_to,
        message: bytes,
        // A receipt or a meeting answer is about another message: a report on its own delivery
        // is not something the person asked for.
        delivery: mail_domain::DeliveryReport::Unrequested,
    })
}

/// The `message/disposition-notification` fields, RFC 8098 §3.1.
fn notification(reporting: &Reporting<'_>, original: &Message<'_>, id: Option<&str>) -> String {
    let mut out = String::new();
    let _ = write!(out, "Reporting-UA: {}\r\n", one_line(reporting.agent));
    // Copied when the original carried one (§3.2.3): it is what the sender's own system called
    // this recipient, which can differ from the address the message finally reached.
    if let Some(recipient) = raw_field(original, "Original-Recipient") {
        let _ = write!(out, "Original-Recipient: {}\r\n", one_line(&recipient));
    }
    let _ = write!(
        out,
        "Final-Recipient: rfc822;{}\r\n",
        crate::build::mailbox(&reporting.reader.from.email)
    );
    if let Some(id) = id {
        let _ = write!(out, "Original-Message-ID: <{id}>\r\n");
    }
    out.push_str("Disposition: manual-action/MDN-sent-manually; displayed\r\n");
    out
}

/// The originator fields the original's author wrote, as the `text/rfc822-headers` part.
fn original_headers(original: &[u8], message: &Message<'_>) -> MimePart<'static> {
    const KEPT: &[&str] = &[
        "from",
        "to",
        "cc",
        "subject",
        "date",
        "message-id",
        "in-reply-to",
        "references",
    ];
    let mut block = Vec::new();
    for header in message.headers() {
        if !KEPT
            .iter()
            .any(|name| header.name.as_str().eq_ignore_ascii_case(name))
        {
            continue;
        }
        // The field exactly as it arrived, name through line ending.
        let start = header.offset_field as usize;
        let end = header.offset_end as usize;
        if let Some(field) = original.get(start..end) {
            block.extend_from_slice(field);
            if !field.ends_with(b"\n") {
                block.extend_from_slice(b"\r\n");
            }
        }
    }
    let part = MimePart::new(
        "text/rfc822-headers",
        BodyPart::Binary(block.clone().into()),
    );
    if block.is_ascii() {
        part.transfer_encoding("7bit")
    } else {
        // Base64 rather than raw 8-bit: the receipt then needs no 8BITMIME from anyone.
        part
    }
}

fn headers_parser() -> MessageParser {
    MessageParser::new()
        .with_mime_headers()
        .with_message_ids()
        .header_date(HeaderName::Date)
        .header_text(HeaderName::Subject)
        .header_address(HeaderName::From)
        .header_address(HeaderName::DispositionNotificationTo)
        .header_address(HeaderName::ReturnPath)
}

/// An unstructured field's value by name, trimmed, when present and not empty.
fn raw_field(message: &Message<'_>, name: &str) -> Option<String> {
    message
        .headers()
        .iter()
        .find(|h| h.name.as_str().eq_ignore_ascii_case(name))
        .and_then(|h| h.value.as_text())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// A value safe to write after a field name: cut at the first control character, so a hostile
/// value cannot start a header of its own.
fn one_line(value: &str) -> String {
    value.chars().take_while(|c| !c.is_control()).collect()
}
