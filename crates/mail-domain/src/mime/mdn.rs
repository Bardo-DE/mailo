//! The report that answers a read receipt's request (RFC 8098). Whether a message asks for one is
//! `email_headers::ReceiptRequest`'s.
//!
//! It reads the original's raw bytes, never a stored [`mail_domain::Message`]: the headers that
//! matter here (`Disposition-Notification-To`, `Return-Path`, `Original-Recipient`) are not
//! fields of the domain message, and adding three columns to every stored message to answer a
//! question asked of a handful is the wrong trade.
//!
//! Nothing here decides to send. [`receipt`] builds bytes when asked; the asking is the user's.

use crate::mime::MimeError;
use crate::mime::build::Posting;
use crate::{Address, DraftId, Identity};
use email_headers::ReceiptRequest;
use jiff::Timestamp;
use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address as MailAddress;
use mail_builder::headers::raw::Raw;
use mail_builder::mime::{BodyPart, MimePart};
use mail_parser::{HeaderName, Headers, MessageParser};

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
    /// The receipt's prose. This module writes no sentence a person reads; the caller words it.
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
    // Only the header block is read from here on, so only it is parsed. Not a message at all
    // asks for no receipt.
    let original = crate::mime::parse::repaired(original);
    let parsed = MessageParser::default()
        .parse_headers(&original)
        .ok_or(MimeError::MissingHeader("Disposition-Notification-To"))?;
    let message = parsed.root();
    let ask = ReceiptRequest::from_message(message, &crate::mime::parse::header_limits())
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
    let headers = message.headers();

    let reader = &reporting.reader.from;
    let original_id = crate::mime::parse::ids(headers, HeaderName::MessageId)
        .next()
        .map(|id| id.to_string());
    let subject = message.subject().unwrap_or("").trim();
    let id = crate::mime::build::id_at(reporting.id, reader);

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
                notification(reporting, headers, original_id.as_deref())
                    .into_bytes()
                    .into(),
            ),
        )
        .transfer_encoding("7bit"),
    ];
    if reporting.headers == OriginalHeaders::Included {
        parts.push(original_headers(&original, headers));
    }

    let rcpt_to: Vec<String> = notify_to
        .iter()
        .map(|addr| crate::mime::build::mailbox(&addr.email))
        .filter(|email| !email.is_empty())
        .collect();
    if rcpt_to.is_empty() {
        return Err(MimeError::NoRecipients);
    }

    let mut builder = MessageBuilder::new()
        .from(crate::mime::build::mail_addr(reader))
        .to(MailAddress::new_list(
            notify_to
                .iter()
                .map(crate::mime::build::mail_addr)
                .collect(),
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
        mail_from: crate::mime::build::mailbox(&reader.email),
        rcpt_to,
        message: bytes,
        // A receipt or a meeting answer is about another message: a report on its own delivery
        // is not something the person asked for.
        delivery: crate::DeliveryReport::Unrequested,
    })
}

/// The `message/disposition-notification` fields, RFC 8098 §3.1.
fn notification(reporting: &Reporting<'_>, original: Headers<'_>, id: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str(&format!("Reporting-UA: {}\r\n", one_line(reporting.agent)));
    // Copied when the original carried one (§3.2.3): it is what the sender's own system called
    // this recipient, which can differ from the address the message finally reached.
    if let Some(recipient) = raw_field(original, "Original-Recipient") {
        out.push_str(&format!("Original-Recipient: {}\r\n", one_line(&recipient)));
    }
    out.push_str(&format!(
        "Final-Recipient: rfc822;{}\r\n",
        crate::mime::build::mailbox(&reporting.reader.from.email)
    ));
    if let Some(id) = id {
        out.push_str(&format!("Original-Message-ID: <{id}>\r\n"));
    }
    out.push_str("Disposition: manual-action/MDN-sent-manually; displayed\r\n");
    out
}

/// The originator fields the original's author wrote, as the `text/rfc822-headers` part.
fn original_headers(original: &[u8], headers: Headers<'_>) -> MimePart<'static> {
    const KEPT: &[HeaderName<'static>] = &[
        HeaderName::From,
        HeaderName::To,
        HeaderName::Cc,
        HeaderName::Subject,
        HeaderName::Date,
        HeaderName::MessageId,
        HeaderName::InReplyTo,
        HeaderName::References,
    ];
    let mut block = Vec::new();
    for header in headers
        .iter()
        .filter(|header| KEPT.contains(&header.name()))
    {
        // The field exactly as it arrived, name through line ending.
        if let Some(field) =
            crate::mime::build::field_span(&header).and_then(|span| original.get(span))
        {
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

/// An unstructured field's value by name, trimmed, when present and not empty.
fn raw_field(headers: Headers<'_>, name: &str) -> Option<String> {
    headers
        .all(name)
        .next()
        .and_then(|header| header.value().as_text())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// A value safe to write after a field name: cut at the first control character, so a hostile
/// value cannot start a header of its own.
fn one_line(value: &str) -> String {
    value.chars().take_while(|c| !c.is_control()).collect()
}
