//! A message's request for a read receipt (RFC 8098 §2): whether it asks, and to where.
//!
//! Only the asking is read here. Answering is the caller's, and nothing here decides to answer.

use crate::Limits;
use crate::charset::decode_headers_with;
use crate::header::split_head;
use mail_parser::{HeaderName, Message, MessageParser, MimeHeaders};

/// A mailbox: an address, and the display name that came with it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Mailbox {
    /// The display name, trimmed; `None` when there is none.
    pub name: Option<String>,
    /// The addr-spec: `local@domain`, with no control character in it.
    pub address: String,
}

/// A message's request for a read receipt.
///
/// ```
/// use email_headers::{ReceiptRequest, ReturnPathCheck};
///
/// let raw = b"Return-Path: <bounce@example.test>\r\n\
///             Disposition-Notification-To: Ada <ada@example.test>\r\n\r\nbody";
/// let ask = ReceiptRequest::from_message(raw).unwrap();
/// assert_eq!(ask.notify_to[0].address, "ada@example.test");
/// assert_eq!(ask.return_path, ReturnPathCheck::Agrees);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReceiptRequest {
    /// Where the receipt would go: the `Disposition-Notification-To` mailboxes. Never empty.
    pub notify_to: Vec<Mailbox>,
    /// How that address compares with the message's return path.
    pub return_path: ReturnPathCheck,
}

/// Whether the receipt would go where the message came from.
///
/// RFC 8098 §2.1: a request whose address differs from the `Return-Path` is one to be wary of,
/// since anyone can write the header and a receipt confirms to its reader that this mailbox
/// exists and is read. Compared by domain: a list or a newsletter routinely has a `bounce+…`
/// return path on its own domain, and that is not what the warning is about.
///
/// Not `#[non_exhaustive]`: a program that decides what to show on each answer should be told by
/// the compiler when there is a fourth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnPathCheck {
    /// Every receipt address is on the return path's domain.
    Agrees,
    /// At least one is not. Show this before asking.
    Differs {
        /// The `Return-Path` mailbox it differs from.
        return_path: String,
    },
    /// No usable `Return-Path` (absent, or the null `<>`): nothing to compare with.
    Unknown,
}

impl Mailbox {
    /// A mailbox with the display name that came with it, if any.
    #[must_use]
    pub fn new(name: Option<String>, address: impl Into<String>) -> Mailbox {
        Mailbox {
            name,
            address: address.into(),
        }
    }
}

impl ReceiptRequest {
    /// A request to `notify_to`, with the answer of the return-path comparison.
    #[must_use]
    pub fn new(notify_to: Vec<Mailbox>, return_path: ReturnPathCheck) -> ReceiptRequest {
        ReceiptRequest {
            notify_to,
            return_path,
        }
    }

    /// Whether `raw` asks for a read receipt, and to where, with [`Limits::default`].
    ///
    /// `None` when it does not ask, when every address it names is unusable, when it names
    /// more than [`Limits::max_notify_to`] (a request to a crowd is read as no request at
    /// all), or when the message is itself a disposition notification: RFC 8098 §3 forbids
    /// answering one, which is what stops two clients receipting each other's receipts for ever.
    #[must_use]
    pub fn from_message(raw: &[u8]) -> Option<ReceiptRequest> {
        ReceiptRequest::from_message_with(raw, &Limits::default())
    }

    /// [`ReceiptRequest::from_message`] with the bounds in `limits`. Only the header block is
    /// read, up to [`Limits::max_headers`].
    #[must_use]
    pub fn from_message_with(raw: &[u8], limits: &Limits) -> Option<ReceiptRequest> {
        let head = split_head(raw).0;
        let head = head.get(..limits.max_headers).unwrap_or(head);
        let decoded = decode_headers_with(head, limits);
        let head = decoded.as_deref().unwrap_or(head);
        let message = parser().parse_headers(head)?;
        if is_disposition_report(&message) {
            return None;
        }
        let notify_to = mailboxes(&message, limits.max_notify_to)?;
        let return_path = compare(&notify_to, return_path(&message));
        Some(ReceiptRequest {
            notify_to,
            return_path,
        })
    }
}

fn parser() -> MessageParser {
    MessageParser::new()
        .with_mime_headers()
        .header_address(HeaderName::DispositionNotificationTo)
        .header_address(HeaderName::ReturnPath)
}

fn is_disposition_report(message: &Message<'_>) -> bool {
    message.content_type().is_some_and(|ct| {
        ct.ctype().eq_ignore_ascii_case("multipart")
            && ct
                .subtype()
                .is_some_and(|sub| sub.eq_ignore_ascii_case("report"))
            && ct
                .attribute("report-type")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("disposition-notification"))
    })
}

/// The distinct usable mailboxes of `Disposition-Notification-To`; `None` when there are none,
/// or more than `max`. Reading stops one past `max`, so a header naming thousands costs no more
/// than one naming a handful.
fn mailboxes(message: &Message<'_>, max: usize) -> Option<Vec<Mailbox>> {
    let mut out: Vec<Mailbox> = Vec::new();
    for value in message.header_values(HeaderName::DispositionNotificationTo) {
        let Some(list) = value.as_address() else {
            continue;
        };
        for addr in list.iter() {
            let Some(email) = addr.address().map(str::trim).filter(|e| is_mailbox(e)) else {
                continue;
            };
            if out
                .iter()
                .any(|kept| kept.address.eq_ignore_ascii_case(email))
            {
                continue;
            }
            if out.len() >= max {
                return None;
            }
            out.push(Mailbox {
                name: addr
                    .name()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
                address: email.to_owned(),
            });
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The topmost `Return-Path`, the one the final delivery wrote, when it names a mailbox.
fn return_path(message: &Message<'_>) -> Option<String> {
    let value = message.header_values(HeaderName::ReturnPath).next()?;
    let addr = value.as_address()?.first()?.address()?.trim();
    is_mailbox(addr).then(|| addr.to_owned())
}

fn compare(to: &[Mailbox], return_path: Option<String>) -> ReturnPathCheck {
    let Some(path) = return_path else {
        return ReturnPathCheck::Unknown;
    };
    let path_domain = domain_of(&path);
    if to
        .iter()
        .all(|addr| domain_of(&addr.address).eq_ignore_ascii_case(path_domain))
    {
        ReturnPathCheck::Agrees
    } else {
        ReturnPathCheck::Differs { return_path: path }
    }
}

fn domain_of(email: &str) -> &str {
    email
        .rsplit_once('@')
        .map(|(_, domain)| domain.trim_end_matches('.'))
        .unwrap_or("")
}

/// Something with a local part, an `@` and a domain, and no control characters.
fn is_mailbox(email: &str) -> bool {
    email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && !domain.is_empty() && !email.chars().any(char::is_control)
    })
}
