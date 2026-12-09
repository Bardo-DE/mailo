//! RFC 5322 / MIME bytes to domain values.

use crate::MimeError;
use crate::flowed::{Delsp, Flowed};
use jiff::Timestamp;
use mail_domain::{Address, Inline, normalize_id};
use mail_parser::{HeaderName, HeaderValue, Message, MessageParser, MimeHeaders, PartType};
use std::collections::HashSet;

/// One part worth keeping: an attachment, or an image the HTML body references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPart {
    pub name: String,
    /// The declared media type, untrusted. Never used to decide how to execute anything.
    pub mime: String,
    pub bytes: Vec<u8>,
    pub inline: Inline,
    /// Left on the server when the message was fetched, so `bytes` is empty. Only ever set by
    /// [`parse_reconstructed`]; [`parse`] reads no marker and sets `None`.
    pub remote: Option<RemotePart>,
}

/// Where a part left on the server is, and how big it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePart {
    /// The IMAP section: `"2"`, `"1.3"`.
    pub section: mail_domain::Section,
    /// Size on the server, before transfer decoding.
    pub octets: u64,
}

/// Everything a message's bytes say about it.
///
/// Deliberately *not* a [`mail_domain::Message`]: that needs a `MessageId`, `ThreadId`,
/// `AccountId` and a stored `BlobId`, none of which the bytes can supply. The caller assigns
/// those and assembles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// The `Message-ID`, normalized by [`mail_domain::normalize_id`]. `None` when absent or
    /// unusable, in which case the caller must fall back to [`mail_domain::MessageKey::Synthetic`].
    pub rfc_message_id: Option<String>,
    /// `None` when the `Date` header is absent or unparseable — common, and not an error.
    /// The caller substitutes the server's internal date.
    pub date: Option<Timestamp>,
    pub from: Option<Address>,
    /// Empty when absent. A reply goes here in preference to `from`.
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    /// Normalized like `rfc_message_id`.
    pub in_reply_to: Option<String>,
    /// Normalized, oldest first, duplicates removed.
    pub references: Vec<String>,
    pub text: Option<String>,
    /// `format` and `delsp` on the text/plain part [`Self::text`] was taken from.
    ///
    /// Not the first text/plain in the tree. An attached note carries its own
    /// parameters, and they do not describe the body. [`Flowed::Fixed`] when
    /// there is no text part.
    pub flowed: Flowed,
    /// Raw, unsanitized. Sanitization happens at render time; see `mail_logic::reader`'s `sanitize`.
    pub html: Option<String>,
    pub attachments: Vec<ParsedPart>,
    /// The body's `Content-Language` (its own part's, else the message's), as written: a list
    /// of language tags, `None` when neither says. A hint for `mail_logic::reader`'s `script`.
    pub content_language: Option<String>,
    /// The `charset` the body's part was sent in (else the message's), as written, before the
    /// body was decoded to [`Self::text`] or [`Self::html`]. A hint for `mail_logic::reader`'s `script`: Big5
    /// and Shift_JIS say more about a text's script than its code points do.
    pub charset: Option<String>,
}

/// Parse a whole RFC 5322 message.
///
/// Must not fail on mail that is merely malformed — a broken `Date`, a missing `Message-ID`,
/// a mislabelled charset, an 8-bit header. Those are facts to record, not errors. Reserve
/// [`MimeError::Unparseable`] for bytes that are not a message at all.
///
/// ```
/// let raw = b"From: Ada <ada@example.test>\r\nTo: bob@example.test\r\n\
///             Subject: Hello\r\nMessage-ID: <1@example.test>\r\n\r\nHi Bob.\r\n";
/// let parsed = mail_mime::parse(raw).unwrap();
/// assert_eq!(parsed.subject, "Hello");
/// assert_eq!(parsed.from.unwrap().email, "ada@example.test");
/// assert_eq!(parsed.text.as_deref().map(str::trim), Some("Hi Bob."));
///
/// // Bytes that are not a message are an error value, never a panic.
/// assert!(mail_mime::parse(b"\x00\x01\x02").is_err());
/// ```
pub fn parse(raw: &[u8]) -> Result<Parsed, MimeError> {
    parse_as(raw, Markers::Ignore)
}

/// What a person reads in a message, as plain text: its `text/plain` body, or the text of its
/// HTML where it has none, which is how most mail from a service arrives. `None` for bytes that
/// are not a message, or a message with neither.
///
/// ```
/// let raw = b"From: a@example.test\r\nContent-Type: text/html\r\n\r\n<p>Your code is <b>4821</b></p>\r\n";
/// let text = mail_mime::parse::readable_text(raw).unwrap();
/// assert!(text.contains("Your code is 4821"), "{text}");
/// ```
pub fn readable_text(raw: &[u8]) -> Option<String> {
    // Bytes that are not a message have no text to read, which is all this asks.
    let parsed = parse(raw).ok()?;
    parsed.text.or_else(|| {
        parsed
            .html
            .map(|html| mail_parser::decoders::html::html_to_text(&html))
    })
}

/// Parse a message [`crate::reconstruct`] rebuilt, reading which parts it left on the server.
///
/// Only for bytes that function wrote. It removes any marker the server's copy carried, so the
/// markers in its output are its own; the same markers in a message straight off the wire are
/// the sender's, and [`parse`] is what that gets.
pub fn parse_reconstructed(raw: &[u8]) -> Result<Parsed, MimeError> {
    parse_as(raw, Markers::Trust)
}

/// Whether the reconstruction markers mean anything in these bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Markers {
    Ignore,
    Trust,
}

fn parse_as(raw: &[u8], markers: Markers) -> Result<Parsed, MimeError> {
    // A header is `name ":" value`. Bytes with no colon are not a message; the parser
    // will otherwise treat a run of NULs as a header name and hand back an empty shell.
    if !raw.contains(&b':') {
        return Err(not_a_message());
    }
    // Header fields in some legacy 8-bit charset are decoded to UTF-8 first; the parser below
    // would otherwise turn each of their bytes into U+FFFD. `None` is the common case: the
    // headers were already UTF-8 (or ASCII) and the bytes are parsed as they came.
    let rewritten = email_headers::decode_headers(raw);
    let raw = rewritten.as_deref().unwrap_or(raw);
    // `MessageParser::default()` has an empty header map, which selects the built-in
    // structured parsers (dates, addresses, ids, MIME). It returns `None` only when it
    // could not find a single header.
    let Some(message) = MessageParser::default().parse(raw) else {
        return Err(not_a_message());
    };
    if message.parts.is_empty() {
        return Err(not_a_message());
    }
    Ok(assemble(&message, markers))
}

fn not_a_message() -> MimeError {
    MimeError::Unparseable("no RFC 5322 header was found".to_owned())
}

fn assemble(message: &Message<'_>, markers: Markers) -> Parsed {
    let (text, html, attachments, flowed) = bodies(message, markers);
    let (content_language, charset) = language_hints(message);
    Parsed {
        content_language,
        charset,
        rfc_message_id: ids(message, HeaderName::MessageId).next(),
        date: message_date(message),
        from: addresses(message, HeaderName::From).into_iter().next(),
        reply_to: addresses(message, HeaderName::ReplyTo),
        to: addresses(message, HeaderName::To),
        cc: addresses(message, HeaderName::Cc),
        bcc: addresses(message, HeaderName::Bcc),
        subject: message.subject().unwrap_or("").to_owned(),
        // One slot. The last id is the immediate parent; threading appends this one value
        // after `references`, so an earlier id would point the reply at the wrong message.
        in_reply_to: ids(message, HeaderName::InReplyTo).last(),
        references: reference_ids(message),
        text,
        flowed,
        html,
        attachments,
    }
}

fn message_date(message: &Message<'_>) -> Option<Timestamp> {
    let parsed = message.date()?;
    if !parsed.is_valid() {
        return None;
    }
    Timestamp::from_second(parsed.to_timestamp()).ok()
}

fn addresses(message: &Message<'_>, name: HeaderName<'static>) -> Vec<Address> {
    let mut out = Vec::new();
    for value in message.header_values(name) {
        let Some(list) = value.as_address() else {
            continue;
        };
        for addr in list.iter() {
            let Some(email) = addr
                .address()
                .map(str::trim)
                .filter(|email| !email.is_empty())
            else {
                continue;
            };
            let name = addr
                .name()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned);
            out.push(Address {
                name,
                email: email.to_owned(),
            });
        }
    }
    out
}

/// The ids a field holds, in order, each through [`normalize_id`]. An unusable id (empty after
/// it) is absent.
pub(crate) fn ids<'m>(
    message: &'m Message<'_>,
    name: HeaderName<'static>,
) -> impl Iterator<Item = String> + 'm {
    message
        .header_values(name)
        .filter_map(HeaderValue::as_text_list)
        .flatten()
        .map(|raw| normalize_id(raw))
        .filter(|id| !id.is_empty())
}

/// Oldest first. The first spelling of a repeated id wins, which keeps the oldest position.
fn reference_ids(message: &Message<'_>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids(message, HeaderName::References)
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

/// Text and HTML come from the parts mail-parser chose as bodies. A `text/plain` or
/// `text/html` part it filed as an attachment is lifted back when we have no body of that
/// kind and the part is not `Content-Disposition: attachment` — `multipart/related` does
/// this to a root part that is not first. An attached `.html` file stays an attachment.
fn bodies(
    message: &Message<'_>,
    markers: Markers,
) -> (Option<String>, Option<String>, Vec<ParsedPart>, Flowed) {
    // The same part `text` is read from. `text_bodies` is mail-parser's choice
    // of body, which is not "the first text/plain in the tree".
    let chosen = message
        .text_bodies()
        .find(|part| matches!(part.body, PartType::Text(_)));
    let mut text = chosen.and_then(|part| match &part.body {
        PartType::Text(text) => Some(text.to_string()),
        _ => None,
    });
    let mut flowed = chosen.map(flowed_of);
    let mut html = part_html(message.html_bodies());
    let mut attachments = Vec::new();
    for part in message.attachments() {
        if matches!(part.body, PartType::Multipart(_)) {
            continue;
        }
        if text.is_none() && is_loose_text(part) {
            text = part.text_contents().map(str::to_owned);
            flowed = Some(flowed_of(part));
            continue;
        }
        if html.is_none() && is_loose_html(part) {
            html = part.text_contents().map(str::to_owned);
            continue;
        }
        if is_calendar_alternative(part) {
            continue;
        }
        let index = attachments.len() + 1;
        attachments.push(ParsedPart {
            name: part_name(part, index),
            mime: part_mime(part),
            bytes: part.contents().to_vec(),
            inline: part_inline(part),
            remote: match markers {
                Markers::Trust => remote_part(part),
                Markers::Ignore => None,
            },
        });
    }
    (text, html, attachments, flowed.unwrap_or(Flowed::Fixed))
}

/// What the body's own part says about its language: its `Content-Language`, and the `charset`
/// it was sent in, each falling back to the message's top-level header. The HTML body's part
/// when there is one, as that is the body a reader sees; else the text body's.
fn language_hints(message: &Message<'_>) -> (Option<String>, Option<String>) {
    let body = message
        .html_bodies()
        .find(|part| matches!(part.body, PartType::Html(_)))
        .or_else(|| {
            message
                .text_bodies()
                .find(|part| matches!(part.body, PartType::Text(_)))
        });
    let charset_of = |part: &mail_parser::MessagePart<'_>| {
        part.content_type()
            .and_then(|ct| ct.attribute("charset"))
            .map(str::trim)
            .filter(|charset| !charset.is_empty())
            .map(str::to_owned)
    };
    let language_of = |value: &mail_parser::HeaderValue<'_>| {
        let tags: Vec<&str> = match value {
            mail_parser::HeaderValue::Text(text) => vec![text.as_ref()],
            mail_parser::HeaderValue::TextList(list) => list.iter().map(AsRef::as_ref).collect(),
            _ => Vec::new(),
        };
        let joined = tags
            .iter()
            .map(|tag| tag.trim())
            .filter(|tag| !tag.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        (!joined.is_empty()).then_some(joined)
    };
    let language = body
        .and_then(|part| language_of(part.content_language()))
        .or_else(|| language_of(message.content_language()));
    let charset = body
        .and_then(charset_of)
        .or_else(|| message.parts.first().and_then(charset_of));
    (language, charset)
}

/// `format` and `delsp` on this part. Anything other than `format=flowed` is fixed,
/// and `delsp` is only meaningful once the part says it flows.
fn flowed_of(part: &mail_parser::MessagePart<'_>) -> Flowed {
    let Some(ct) = part.content_type() else {
        return Flowed::Fixed;
    };
    let format = ct.attribute("format").unwrap_or("fixed");
    if !format.eq_ignore_ascii_case("flowed") {
        return Flowed::Fixed;
    }
    let delsp = if ct
        .attribute("delsp")
        .is_some_and(|value| value.eq_ignore_ascii_case("yes"))
    {
        Delsp::Yes
    } else {
        Delsp::No
    };
    Flowed::Flowed { delsp }
}

/// The reconstruction markers on `part`, when it carries both and they parse.
fn remote_part(part: &mail_parser::MessagePart<'_>) -> Option<RemotePart> {
    let field = |name: &str| {
        part.headers()
            .iter()
            .find(|h| h.name.as_str().eq_ignore_ascii_case(name))
            .and_then(|h| h.value.as_text())
            .map(|v| v.trim().to_owned())
    };
    Some(RemotePart {
        section: field(crate::reconstruct::REMOTE_SECTION)?.parse().ok()?,
        octets: field(crate::reconstruct::REMOTE_OCTETS)?.parse().ok()?,
    })
}

fn part_html<'a>(
    mut parts: impl Iterator<Item = &'a mail_parser::MessagePart<'a>>,
) -> Option<String> {
    parts.find_map(|part| match &part.body {
        PartType::Html(html) => Some(html.to_string()),
        _ => None,
    })
}

fn is_loose_text(part: &mail_parser::MessagePart<'_>) -> bool {
    matches!(part.body, PartType::Text(_)) && part.content_id().is_none() && !is_attachment(part)
}

fn is_loose_html(part: &mail_parser::MessagePart<'_>) -> bool {
    matches!(part.body, PartType::Html(_)) && !is_attachment(part)
}

fn is_attachment(part: &mail_parser::MessagePart<'_>) -> bool {
    part.content_disposition()
        .is_some_and(|disposition| disposition.is_attachment())
}

/// An iMIP invitation's `text/calendar` alternative (RFC 6047 §2.4): the message itself in a
/// calendar's form, beside the text a person reads, as `text/html` is beside `text/plain`. It is
/// no file the sender attached, so it is no attachment; the invitation is read from the raw
/// message (`imip::calendar_part`). A calendar the sender did attach (by disposition or by
/// name) stays one.
fn is_calendar_alternative(part: &mail_parser::MessagePart<'_>) -> bool {
    let calendar = part.content_type().is_some_and(|ct| {
        ct.ctype().trim().eq_ignore_ascii_case("text")
            && ct
                .subtype()
                .is_some_and(|sub| sub.trim().eq_ignore_ascii_case("calendar"))
    });
    calendar && !is_attachment(part) && part.attachment_name().is_none()
}

/// The part's own file name, or, for one sent without a name, "Attachment N" with the
/// extension its type usually has, as a person would name it.
fn part_name(part: &mail_parser::MessagePart<'_>, index: usize) -> String {
    part.attachment_name()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let extension = extension_of(&part_mime(part));
            format!("Attachment {index}{extension}")
        })
}

/// The extension a person knows a type by, where `mime_guess` would answer another (it lists a
/// type's extensions alphabetically: `asm` for text, `jfif` for JPEG, `htm` for HTML) or none.
const PREFERRED: &[(&str, &str)] = &[
    ("text/plain", "txt"),
    ("image/jpeg", "jpg"),
    ("text/calendar", "ics"),
    ("application/ics", "ics"),
    ("text/vcard", "vcf"),
    ("text/x-vcard", "vcf"),
];

/// The extension, with its dot, an unnamed part of type `mime` is given: [`PREFERRED`] first,
/// else the one `mime_guess` lists that is spelled like the type's subtype (`html`, `png`,
/// `pdf`), else the first it lists. None for a type it does not know.
fn extension_of(mime: &str) -> String {
    if let Some((_, extension)) = PREFERRED.iter().find(|(known, _)| *known == mime) {
        return format!(".{extension}");
    }
    // A sender's `*/*` is no type, and the lookup would answer it with every extension.
    let extensions = match mime_guess::get_mime_extensions_str(mime) {
        Some(extensions) if !mime.contains('*') => extensions,
        _ => return String::new(),
    };
    let subtype = mime.rsplit_once('/').map_or("", |(_, sub)| sub);
    extensions
        .iter()
        .find(|extension| **extension == subtype)
        .or_else(|| extensions.first())
        .map_or_else(String::new, |extension| format!(".{extension}"))
}

fn part_mime(part: &mail_parser::MessagePart<'_>) -> String {
    let Some(ct) = part.content_type() else {
        return "application/octet-stream".to_owned();
    };
    let top = ct.ctype().trim();
    if top.is_empty() {
        return "application/octet-stream".to_owned();
    }
    match ct.subtype().map(str::trim).filter(|sub| !sub.is_empty()) {
        Some(sub) => format!("{top}/{sub}").to_ascii_lowercase(),
        None => top.to_ascii_lowercase(),
    }
}

/// `Content-ID` with the angle brackets removed. Case is preserved: a renderer matches
/// this string against `cid:` URLs, and message-ids' lowercasing rule does not apply.
fn part_inline(part: &mail_parser::MessagePart<'_>) -> Inline {
    let Some(raw) = part.content_id() else {
        return Inline::Attached;
    };
    let trimmed = raw.trim();
    let core = match (
        trimmed.starts_with('<'),
        trimmed.ends_with('>'),
        trimmed.len(),
    ) {
        (true, true, len) if len >= 2 => trimmed[1..len - 1].trim(),
        _ => trimmed,
    };
    if core.is_empty() {
        Inline::Attached
    } else {
        Inline::Embedded {
            cid: core.to_owned(),
        }
    }
}

#[cfg(test)]
mod extension_tests {
    use super::extension_of;

    #[test]
    fn a_part_without_a_name_gets_the_extension_people_know_its_type_by() {
        for (mime, want) in [
            ("image/jpeg", ".jpg"),
            ("text/calendar", ".ics"),
            ("application/ics", ".ics"),
            ("text/vcard", ".vcf"),
            ("text/x-vcard", ".vcf"),
            ("text/plain", ".txt"),
            ("application/pdf", ".pdf"),
            ("image/png", ".png"),
            ("text/html", ".html"),
            ("*/*", ""),
        ] {
            assert_eq!(extension_of(mime), want, "{mime}");
        }
    }
}
