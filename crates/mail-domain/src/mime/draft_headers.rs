//! What a draft copy's headers and part tree say that [`Parsed`](crate::mime::Parsed) does not,
//! and whether a draft can hold the message at all.

use crate::mime::MimeError;
use crate::mime::parse::{addresses, not_a_message, repaired};
use crate::{BlobHash, DeliveryReport, Priority, RfcMessageId};
use mail_parser::{HeaderName, Headers, MessageParser, MessagePart};

/// What a draft takes from a copy's headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftHeaders {
    /// `From` is missing or empty, as Outlook leaves it until the message is sent.
    pub sender_unsaid: bool,
    pub priority: Priority,
    /// `Disposition-Notification-To` as written: the copy asks for a read receipt there.
    pub receipt_to: Option<String>,
    /// `Auto-Submitted` says a program wrote it.
    pub automatic: bool,
    /// The message it forwards, as [`draft_copy`](crate::mime::draft_copy) names it.
    pub forward_of: Option<RfcMessageId>,
    /// Whether a delivery report is to be asked for, as the same names it.
    pub delivery: DeliveryReport,
    /// The hashes of the attachments in the order the draft had them; empty where unsaid.
    pub order: Vec<BlobHash>,
    /// Where the HTML of a message passed on was put, as the same says it.
    pub original: Option<MarkedOriginal>,
}

/// What a draft's copy says of a message it passes on with its HTML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkedOriginal {
    /// How many of the text's last lines are the message's.
    pub lines: usize,
    /// The hash of the HTML inside [`ORIGINAL_OPEN`](crate::mime::ORIGINAL_OPEN).
    pub html: BlobHash,
}

/// Why a message is more than a draft can hold.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unheld {
    #[error(transparent)]
    Unreadable(#[from] MimeError),
    #[error("the message is encrypted")]
    Encrypted,
    #[error("the message is signed")]
    Signed,
    #[error("the message is a calendar invitation")]
    Invitation,
    #[error("another message is shown inside this one")]
    EnclosedMessage,
    #[error("the body is in more than one part")]
    SeveralBodies,
    #[error("a draft cannot hold a {0} part")]
    Part(String),
    #[error("a recipient is not a whole address")]
    Recipient,
    #[error("the message is from more than one address")]
    SeveralSenders,
}

/// The headers of `raw`, when its parts and addresses are ones a draft holds.
pub fn draft_headers(raw: &[u8]) -> Result<DraftHeaders, Unheld> {
    let raw = repaired(raw);
    let message = MessageParser::default()
        .parse(&raw)
        .ok_or_else(not_a_message)?;
    let root = message.root();
    let (mut plain, mut html) = (0, 0);
    for part in root.parts() {
        let essence = essence(part);
        match essence.as_str() {
            "multipart/mixed" | "multipart/alternative" | "multipart/related" => continue,
            "multipart/encrypted"
            | "application/pgp-encrypted"
            | "application/pkcs7-mime"
            | "application/x-pkcs7-mime" => return Err(Unheld::Encrypted),
            "multipart/signed"
            | "application/pgp-signature"
            | "application/pkcs7-signature"
            | "application/x-pkcs7-signature" => return Err(Unheld::Signed),
            "application/ms-tnef" => return Err(Unheld::Part(essence)),
            _ if essence.starts_with("multipart/") => return Err(Unheld::Part(essence)),
            _ => {}
        }
        let attached = part
            .content_disposition()
            .is_some_and(|disposition| disposition.is_attachment());
        if essence.starts_with("message/") {
            if essence == "message/rfc822" && attached {
                continue;
            }
            return Err(Unheld::EnclosedMessage);
        }
        if attached || part.attachment_name().is_some() {
            continue;
        }
        match essence.as_str() {
            "text/plain" => plain += 1,
            "text/html" => html += 1,
            "text/calendar" => return Err(Unheld::Invitation),
            _ if essence.starts_with("text/") => return Err(Unheld::Part(essence)),
            _ => {}
        }
    }
    if plain > 1 || html > 1 {
        return Err(Unheld::SeveralBodies);
    }

    let headers = root.headers();
    // Autocrypt's mark on a draft that is to be encrypted when it is sent.
    if field(headers, "Autocrypt-Draft-State").is_some() {
        return Err(Unheld::Encrypted);
    }
    for name in [HeaderName::To, HeaderName::Cc, HeaderName::Bcc] {
        let written: usize = headers
            .all(name.clone())
            .filter_map(|header| header.value().as_address())
            .map(|list| list.mailboxes().count())
            .sum();
        if written != addresses(headers, name).len() {
            return Err(Unheld::Recipient);
        }
    }
    if addresses(headers, HeaderName::From).len() > 1 {
        return Err(Unheld::SeveralSenders);
    }

    Ok(DraftHeaders {
        sender_unsaid: headers
            .all(HeaderName::From)
            .all(|header| header.raw_value().trim_ascii().is_empty()),
        priority: priority(headers),
        receipt_to: field(headers, "Disposition-Notification-To"),
        automatic: field(headers, "Auto-Submitted")
            .is_some_and(|value| !value.eq_ignore_ascii_case("no")),
        forward_of: field(headers, "X-Mailo-Forward-Of")
            .and_then(|value| RfcMessageId::parse(&value)),
        delivery: match field(headers, "X-Mailo-Delivery") {
            Some(value) if value.eq_ignore_ascii_case("requested") => DeliveryReport::Requested,
            Some(_) | None => DeliveryReport::Unrequested,
        },
        order: headers
            .all("X-Mailo-Order")
            .filter_map(|header| header.value().as_text())
            // A value that is no hash orders nothing
            .filter_map(|value| value.trim().parse().ok())
            .collect(),
        original: field(headers, crate::mime::build::ORIGINAL_HEADER).and_then(|value| {
            // A value that does not read marks nothing
            let (lines, html) = value.trim().split_once(' ')?;
            Some(MarkedOriginal {
                lines: lines.parse().ok()?,
                html: html.parse().ok()?,
            })
        }),
    })
}

/// `type/subtype` in lower case; a part that says neither is `text/plain` (RFC 2045 §5.2).
fn essence(part: MessagePart<'_>) -> String {
    part.content_type().map_or_else(
        || "text/plain".to_owned(),
        |ct| {
            // A type with no subtype matches nothing named above.
            let subtype = ct.subtype().unwrap_or("");
            format!("{}/{}", ct.ctype().trim(), subtype.trim()).to_ascii_lowercase()
        },
    )
}

fn field(headers: Headers<'_>, name: &str) -> Option<String> {
    headers
        .all(name)
        .next()
        .and_then(|header| header.value().as_text())
        .map(|value| value.trim().to_owned())
}

/// `X-Priority` (1 and 2 high, 4 and 5 low), else `Importance`.
fn priority(headers: Headers<'_>) -> Priority {
    match field(headers, "X-Priority").and_then(|value| value.chars().next()) {
        Some('1' | '2') => Priority::High,
        Some('4' | '5') => Priority::Low,
        Some(_) => Priority::Normal,
        None => match field(headers, "Importance") {
            Some(value) if value.eq_ignore_ascii_case("high") => Priority::High,
            Some(value) if value.eq_ignore_ascii_case("low") => Priority::Low,
            Some(_) | None => Priority::Normal,
        },
    }
}
