//! RFC 5322 / MIME bytes to domain values.

use crate::bidi::strip_overrides;
use crate::mime::flowed::{Delsp, Flowed};
use crate::mime::{MimeError, charset};
use crate::{Address, ContentId, Inline, RfcMessageId, media_type};
use jiff::Timestamp;
use mail_parser::{
    HeaderName, Headers, MessageParser, MessagePart, MessageRef, PartKind, TextList,
};
use mime::Mime;
use std::borrow::Cow;
use std::collections::HashSet;

/// One part worth keeping: an attachment, or an image the HTML body references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPart {
    pub name: String,
    /// The declared media type, untrusted. Never used to decide how to execute anything.
    pub mime: Mime,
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
    pub section: crate::Section,
    /// Size on the server, before transfer decoding.
    pub octets: u64,
}

/// Everything a message's bytes say about it.
///
/// Deliberately *not* a [`mail_domain::Message`]: that needs a `MessageId`, `ThreadId`,
/// `AccountId` and a stored `BlobHash`, none of which the bytes can supply. The caller assigns
/// those and assembles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// The `Message-ID`. `None` when absent or unusable, in which case the caller must fall back
    /// to [`mail_domain::MessageKey::Synthetic`].
    pub rfc_message_id: Option<RfcMessageId>,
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
    pub in_reply_to: Option<RfcMessageId>,
    /// Oldest first, duplicates removed.
    pub references: Vec<RfcMessageId>,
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
    /// Whether the message has more than was read: past the most parts, or the deepest nesting,
    /// the parser reads (`mail_parser`'s limits), it stops and keeps what it had, so what is shown
    /// is not the whole message and the person must be told.
    pub cut_short: bool,
}

impl Parsed {
    /// What a person reads in the message, as plain text: its `text/plain` body, or the text of
    /// its HTML where that has nothing in it, or only stands in for it ([`is_stub`]), which is how
    /// most mail from a service arrives.
    /// `None` for a message with neither.
    ///
    /// ```
    /// let raw = b"From: a@example.test\r\nContent-Type: text/html\r\n\r\n<p>Your code is <b>4821</b></p>\r\n";
    /// let words = mail_domain::mime::parse(raw).unwrap().words().unwrap();
    /// assert!(words.contains("Your code is 4821"), "{words}");
    /// ```
    pub fn words(&self) -> Option<String> {
        let plain = self.text.as_ref().filter(|text| !text.trim().is_empty());
        if let Some(text) = plain.filter(|text| !may_be_stub(text)) {
            return Some(text.clone());
        }
        let html = self.html.as_deref().and_then(words_of);
        match (plain, html) {
            (Some(text), Some(html)) if !is_stub(text, &html) => Some(text.clone()),
            (_, Some(html)) => Some(html),
            (_, None) => self.text.clone(),
        }
    }
}

/// Fewer letters than this may only stand in for a message that is written in HTML.
const STUB_MOST: usize = 200;

/// How many times the letters of a stub its message has.
const STUB_TIMES: usize = 4;

/// Whether `text` is short enough to be a stub: the plain text some senders give mail that is
/// really HTML, a word or two or a line asking for another reader.
pub fn may_be_stub(text: &str) -> bool {
    letters(text).nth(STUB_MOST - 1).is_none()
}

/// Whether `text` only stands in for `whole`, the words of the same message's HTML: they say far
/// more, and no line of it is among them. A short message under a long signature is one of their
/// lines. One with a link is kept, as the words of HTML have lost where its links go.
pub fn is_stub(text: &str, whole: &str) -> bool {
    if !may_be_stub(text) || text.contains("://") {
        return false;
    }
    if letters(whole).count() < STUB_TIMES * letters(text).count().max(1) {
        return false;
    }
    let plain = |text: &str| -> String {
        let said = text.chars().filter(|c| c.is_alphanumeric());
        said.flat_map(char::to_lowercase).collect()
    };
    let whole = plain(whole);
    !text
        .lines()
        .map(plain)
        .any(|line| !line.is_empty() && whole.contains(&line))
}

fn letters(text: &str) -> impl Iterator<Item = char> {
    text.chars().filter(|c| !c.is_whitespace())
}

/// The words of `html`; `None` when it has none.
fn words_of(html: &str) -> Option<String> {
    // A head nobody closed would take the body with it.
    [html, from_body(html)]
        .into_iter()
        .map(mail_parser::html_to_text)
        .find(|text| !text.trim().is_empty())
}

/// `html` from its last `<body`, or all of it when it has none.
fn from_body(html: &str) -> &str {
    const BODY: &[u8] = b"<body";
    let start = html
        .as_bytes()
        .windows(BODY.len())
        .rposition(|tag| tag.eq_ignore_ascii_case(BODY));
    // A tag is ASCII, so it starts at a character.
    start.map_or(html, |at| &html[at..])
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
/// let parsed = mail_domain::mime::parse(raw).unwrap();
/// assert_eq!(parsed.subject, "Hello");
/// assert_eq!(parsed.from.unwrap().email, "ada@example.test");
/// assert_eq!(parsed.text.as_deref().map(str::trim), Some("Hi Bob."));
///
/// // Bytes that are not a message are an error value, never a panic.
/// assert!(mail_domain::mime::parse(b"\x00\x01\x02").is_err());
/// ```
pub fn parse(raw: &[u8]) -> Result<Parsed, MimeError> {
    parse_as(raw, Markers::Ignore)
}

/// Parse a message [`crate::mime::reconstruct`] rebuilt, reading which parts it left on the server.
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
    let raw = repaired(raw);
    // `MessageParser::default()` keeps the structured forms of dates, addresses, ids and MIME
    // fields. It returns `None` only when it could not find a single header.
    let message = MessageParser::default()
        .parse(&raw)
        .ok_or_else(not_a_message)?;
    let cut_short = message
        .parts()
        .any(|part| part.flags().contains(mail_parser::PartFlags::LIMIT_REACHED));
    Ok(assemble(message.root(), markers, cut_short))
}

/// The bounds `email_headers` reads under: its own defaults, in one place for this module.
pub(crate) fn header_limits() -> email_headers::Limits {
    email_headers::Limits::default()
}

/// `raw`, with the header fields written in some legacy 8-bit charset decoded to UTF-8, and each
/// charset named as the parser knows it ([`charset::relabelled`]): a parser would otherwise turn
/// their bytes into U+FFFD. The bytes as they came are the common case.
pub(crate) fn repaired(raw: &[u8]) -> Cow<'_, [u8]> {
    charset::relabelled(
        email_headers::decode_headers(raw, &header_limits()).map_or(Cow::Borrowed(raw), Cow::Owned),
    )
}

pub(crate) fn not_a_message() -> MimeError {
    MimeError::Unparseable("no RFC 5322 header was found".to_owned())
}

fn assemble(message: MessageRef<'_>, markers: Markers, cut_short: bool) -> Parsed {
    let headers = message.headers();
    let (text, html, attachments, flowed) = bodies(message, markers);
    let (content_language, charset) = language_hints(message);
    Parsed {
        content_language,
        charset,
        rfc_message_id: ids(headers, HeaderName::MessageId).next(),
        date: message_date(message),
        from: addresses(headers, HeaderName::From).into_iter().next(),
        reply_to: addresses(headers, HeaderName::ReplyTo),
        to: addresses(headers, HeaderName::To),
        cc: addresses(headers, HeaderName::Cc),
        bcc: addresses(headers, HeaderName::Bcc),
        subject: strip_overrides(message.subject().unwrap_or("")),
        // One slot. The last id is the immediate parent; threading appends this one value
        // after `references`, so an earlier id would point the reply at the wrong message.
        in_reply_to: ids(headers, HeaderName::InReplyTo).last(),
        references: reference_ids(headers),
        text,
        flowed,
        html,
        attachments,
        cut_short,
    }
}

fn message_date(message: MessageRef<'_>) -> Option<Timestamp> {
    let parsed = message.date().filter(|date| date.is_valid())?;
    Timestamp::from_second(parsed.to_timestamp()).ok()
}

/// The mailboxes every field of this name holds, in order. What is not an address (no `@`, a
/// space) is dropped: a header that holds such a thing names nobody the message can be answered
/// to.
pub(crate) fn addresses(headers: Headers<'_>, name: HeaderName<'static>) -> Vec<Address> {
    headers
        .all(name)
        .filter_map(|header| header.value().as_address())
        .flat_map(|list| list.mailboxes())
        .filter_map(|mailbox| {
            let email = mailbox
                .address()
                .map(str::trim)
                .filter(|email| !email.is_empty())?
                .parse()
                .ok()?;
            // A name is shown where the address would be, so it may not reorder what is read.
            let name = mailbox
                .name()
                .map(strip_overrides)
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty());
            Some(Address { name, email })
        })
        .collect()
}

/// The ids a field holds, in order, each through [`RfcMessageId::parse`]. An unusable id is
/// absent.
pub(crate) fn ids<'m>(
    headers: Headers<'m>,
    name: HeaderName<'static>,
) -> impl Iterator<Item = RfcMessageId> + 'm {
    headers
        .all(name)
        .filter_map(|header| header.value().as_text_list())
        .flat_map(|list| list.iter())
        .filter_map(RfcMessageId::parse)
}

/// Oldest first. The first spelling of a repeated id wins, which keeps the oldest position.
fn reference_ids(headers: Headers<'_>) -> Vec<RfcMessageId> {
    let mut seen = HashSet::new();
    ids(headers, HeaderName::References)
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

/// Text and HTML come from the parts mail-parser chose as bodies. A `text/plain` or
/// `text/html` part it filed as an attachment is lifted back when we have no body of that
/// kind and the part is not `Content-Disposition: attachment` — `multipart/related` does
/// this to a root part that is not first. An attached `.html` file stays an attachment.
fn bodies(
    message: MessageRef<'_>,
    markers: Markers,
) -> (Option<String>, Option<String>, Vec<ParsedPart>, Flowed) {
    // The same part `text` is read from. `text_body` is mail-parser's choice
    // of body, which is not "the first text/plain in the tree".
    let chosen = message
        .text_body()
        .find(|part| matches!(part.kind(), PartKind::Text));
    let mut text = chosen.and_then(|part| part.text()).map(Cow::into_owned);
    let mut flowed = chosen.map(flowed_of);
    let mut html = html_body(message)
        .and_then(|part| part.text())
        .map(Cow::into_owned);
    let mut attachments = Vec::new();
    for part in message.attachments() {
        if part.is_multipart() {
            continue;
        }
        if text.is_none() && is_loose_text(part) {
            text = part.text().map(Cow::into_owned);
            flowed = Some(flowed_of(part));
            continue;
        }
        if html.is_none() && is_loose_html(part) {
            html = part.text().map(Cow::into_owned);
            continue;
        }
        if is_calendar_alternative(part) {
            continue;
        }
        let index = attachments.len() + 1;
        attachments.push(ParsedPart {
            name: part_name(part, index),
            mime: part_mime(part),
            bytes: part.decoded().into_owned(),
            inline: part_inline(part),
            remote: match markers {
                Markers::Trust => remote_part(part),
                Markers::Ignore => None,
            },
        });
    }
    (text, html, attachments, flowed.unwrap_or(Flowed::Fixed))
}

/// The HTML part mail-parser chose as the body.
fn html_body(message: MessageRef<'_>) -> Option<MessagePart<'_>> {
    message
        .html_body()
        .find(|part| matches!(part.kind(), PartKind::Html))
}

/// What the body's own part says about its language: its `Content-Language`, and the `charset`
/// it was sent in, each falling back to the message's top-level header. The HTML body's part
/// when there is one, as that is the body a reader sees; else the text body's.
fn language_hints(message: MessageRef<'_>) -> (Option<String>, Option<String>) {
    let body = html_body(message).or_else(|| {
        message
            .text_body()
            .find(|part| matches!(part.kind(), PartKind::Text))
    });
    let charset_of = |part: MessagePart<'_>| {
        part.content_type()
            .and_then(|ct| ct.attribute("charset"))
            .map(str::trim)
            .filter(|charset| !charset.is_empty())
            .map(str::to_owned)
    };
    let language_of = |tags: Option<TextList<'_>>| {
        let joined = tags?
            .iter()
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        (!joined.is_empty()).then_some(joined)
    };
    let root = message.root_part();
    let language = body
        .and_then(|part| language_of(part.content_language()))
        .or_else(|| language_of(root.content_language()));
    let charset = body.and_then(charset_of).or_else(|| charset_of(root));
    (language, charset)
}

/// `format` and `delsp` on this part. Anything other than `format=flowed` is fixed,
/// and `delsp` is only meaningful once the part says it flows.
fn flowed_of(part: MessagePart<'_>) -> Flowed {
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
fn remote_part(part: MessagePart<'_>) -> Option<RemotePart> {
    let field = |name: &str| {
        part.headers()
            .all(name)
            .next()
            .and_then(|header| header.value().as_text())
            .map(|value| value.trim().to_owned())
    };
    Some(RemotePart {
        section: field(crate::mime::reconstruct::REMOTE_SECTION)?
            .parse()
            .ok()?,
        octets: field(crate::mime::reconstruct::REMOTE_OCTETS)?
            .parse()
            .ok()?,
    })
}

fn is_loose_text(part: MessagePart<'_>) -> bool {
    matches!(part.kind(), PartKind::Text) && part.content_id().is_none() && !is_attachment(part)
}

fn is_loose_html(part: MessagePart<'_>) -> bool {
    matches!(part.kind(), PartKind::Html) && !is_attachment(part)
}

/// Whether the sender's `Content-Disposition` says `attachment` (which is not whether
/// mail-parser filed the part among its attachments).
fn is_attachment(part: MessagePart<'_>) -> bool {
    part.content_disposition()
        .is_some_and(|disposition| disposition.is_attachment())
}

/// An iMIP invitation's `text/calendar` alternative (RFC 6047 §2.4): the message itself in a
/// calendar's form, beside the text a person reads, as `text/html` is beside `text/plain`. It is
/// no file the sender attached, so it is no attachment; the invitation is read from the raw
/// message (`imip::calendar_part`). A calendar the sender did attach (by disposition or by
/// name) stays one.
fn is_calendar_alternative(part: MessagePart<'_>) -> bool {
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
fn part_name(part: MessagePart<'_>, index: usize) -> String {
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
fn extension_of(mime: &Mime) -> String {
    let essence = mime.essence_str();
    if let Some((_, extension)) = PREFERRED.iter().find(|(known, _)| *known == essence) {
        return format!(".{extension}");
    }
    // A sender's `*/*` is no type, and the lookup would answer it with every extension.
    let extensions = match mime_guess::get_mime_extensions_str(essence) {
        Some(extensions) if !essence.contains('*') => extensions,
        _ => return String::new(),
    };
    let subtype = mime.subtype().as_str();
    extensions
        .iter()
        .find(|extension| **extension == subtype)
        .or_else(|| extensions.first())
        .map_or_else(String::new, |extension| format!(".{extension}"))
}

fn part_mime(part: MessagePart<'_>) -> Mime {
    let Some(ct) = part.content_type() else {
        return mime::APPLICATION_OCTET_STREAM;
    };
    match ct.subtype().map(str::trim).filter(|sub| !sub.is_empty()) {
        Some(sub) => media_type::parse(&format!("{}/{sub}", ct.ctype().trim())),
        None => mime::APPLICATION_OCTET_STREAM,
    }
}

/// `Content-ID` with the angle brackets removed. Case is preserved: a renderer matches
/// this string against `cid:` URLs, and message-ids' lowercasing rule does not apply.
fn part_inline(part: MessagePart<'_>) -> Inline {
    match part.content_id().and_then(ContentId::parse) {
        Some(cid) => Inline::Embedded { cid },
        None => Inline::Attached,
    }
}
