//! What a list message says about leaving the list: `List-Unsubscribe` (RFC 2369),
//! `List-Unsubscribe-Post` (RFC 8058) and `List-Id` (RFC 2919); and about writing to it,
//! `List-Post` (RFC 2369), which a reply to the list is addressed to.
//!
//! Pure: this reads headers and says what could be done. Doing it, an HTTPS `POST` or a message
//! queued for sending, belongs to the caller. A link that is only a web
//! page is reported here and never fetched anywhere: a `GET` on an unsubscribe link is exactly
//! what a mail scanner does by accident, and exactly what a sender can use to confirm that an
//! address is read.

use crate::header::split_head;
use crate::mailto::MailtoUri;
use crate::{HttpsUrl, Limits};
use mail_parser::{HeaderName, MessageParser};

/// Everything a message's list headers say.
///
/// ```
/// use email_headers::{ListHeaders, Unsubscribe};
///
/// let raw = b"List-Id: News <news.example.test>\r\n\
///             List-Unsubscribe: <https://example.test/u/1>, <mailto:leave@example.test>\r\n\
///             List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\r\nbody";
/// let list = ListHeaders::from_message(raw);
/// assert_eq!(list.list_id.as_ref().unwrap().id, "news.example.test");
/// assert!(matches!(list.preferred(), Some(Unsubscribe::OneClick { .. })));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ListHeaders {
    /// `List-Id`, when the message names the list it came through.
    pub list_id: Option<ListId>,
    /// The ways out this message offers, in the order its `List-Unsubscribe` gave them.
    /// Empty when it offers none that can be used.
    pub unsubscribe: Vec<Unsubscribe>,
    /// Where a message to the whole list goes: the addr-specs of `List-Post`'s first usable
    /// `mailto:`. Empty when the message has none, or says `NO` (RFC 2369 §3.4, a list nobody
    /// posts to).
    pub post_to: Vec<String>,
}

/// `List-Id: Description <list.example.test>`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ListId {
    /// The phrase before the id, decoded. `None` when the sender gave only the id.
    pub description: Option<String>,
    /// The id itself, without its angle brackets.
    pub id: String,
}

impl ListId {
    /// A list id with the phrase before it, if any.
    #[must_use]
    pub fn new(description: Option<String>, id: impl Into<String>) -> ListId {
        ListId {
            description,
            id: id.into(),
        }
    }
}

/// One way to leave a list.
///
/// Not `#[non_exhaustive]`: the ways out RFC 2369 and RFC 8058 define are these three, and a
/// caller that acts on one should be told by the compiler when there is a fourth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsubscribe {
    /// RFC 8058: an HTTPS `POST` of `List-Unsubscribe=One-Click` to `url` does it, with no page
    /// to visit and nothing to confirm. Only offered when the message carries
    /// `List-Unsubscribe-Post: List-Unsubscribe=One-Click` as well as an `https:` URI.
    OneClick {
        /// Where the `POST` goes.
        url: HttpsUrl,
    },
    /// A message to send. The list's software reads it and takes the sender off. Its `cc` and
    /// `bcc` are always empty: leaving a list is a message to the list's software, and a URI
    /// that asks for a copy to go to someone else is asking the program to write to a stranger.
    Mailto(MailtoUri),
    /// A page the person may open themselves. Shown, never fetched: see the module docs.
    Web {
        /// The page, as the header gives it.
        url: String,
    },
}

impl ListHeaders {
    /// The way out to take, when there is a choice: one-click, then a message, then a page.
    ///
    /// One-click first because it is the only one that is finished when it returns. A message
    /// is next because it is still done by the program, where a page needs the person.
    pub fn preferred(&self) -> Option<&Unsubscribe> {
        let rank = |method: &Unsubscribe| match method {
            Unsubscribe::OneClick { .. } => 0,
            Unsubscribe::Mailto(_) => 1,
            Unsubscribe::Web { .. } => 2,
        };
        // `min_by_key` keeps the first of equals, so header order breaks ties.
        self.unsubscribe.iter().min_by_key(|method| rank(method))
    }
}

/// The value RFC 8058 requires of `List-Unsubscribe-Post`, and the body the `POST` carries.
pub const ONE_CLICK: &str = "List-Unsubscribe=One-Click";

impl ListHeaders {
    /// Read the list headers of a whole message, with [`Limits::default`].
    ///
    /// Never fails. A message with no list headers, or with ones that are malformed, has no way
    /// out to offer, which is an empty [`ListHeaders`] rather than an error.
    #[must_use]
    pub fn from_message(raw: &[u8]) -> ListHeaders {
        ListHeaders::from_message_with(raw, &Limits::default())
    }

    /// [`ListHeaders::from_message`] with the bounds in `limits`: the header block is read up
    /// to [`Limits::max_headers`], and at most [`Limits::max_uris`] URIs of each field.
    #[must_use]
    pub fn from_message_with(raw: &[u8], limits: &Limits) -> ListHeaders {
        read(raw, limits)
    }
}

fn read(raw: &[u8], limits: &Limits) -> ListHeaders {
    let head = split_head(raw).0;
    let raw = head.get(..limits.max_headers).unwrap_or(head);
    // Only these three headers, as unstructured text: that unfolds them and decodes RFC 2047
    // encoded words, which some senders apply to the whole field. The body is not read.
    let parser = MessageParser::new()
        .header_text(HeaderName::ListUnsubscribe)
        .header_text(HeaderName::ListUnsubscribePost)
        .header_text(HeaderName::ListId)
        .header_text(HeaderName::ListPost)
        .default_header_ignore();
    let Some(message) = parser.parse_headers(raw) else {
        return ListHeaders::default();
    };
    let values = |name: HeaderName<'static>| -> Vec<String> {
        message
            .header_values(name)
            .filter_map(|value| value.as_text().map(str::to_owned))
            .collect()
    };
    let one_click = values(HeaderName::ListUnsubscribePost)
        .iter()
        .any(|value| value.trim() == ONE_CLICK);
    let uris: Vec<String> = values(HeaderName::ListUnsubscribe)
        .iter()
        .flat_map(|value| uris_of(value, limits))
        .take(limits.max_uris)
        .collect();
    ListHeaders {
        list_id: values(HeaderName::ListId)
            .first()
            .and_then(|value| list_id(value)),
        unsubscribe: methods(&uris, one_click, limits),
        post_to: values(HeaderName::ListPost)
            .iter()
            .flat_map(|value| posts_to(value, limits))
            .collect(),
    }
}

/// The addresses one `List-Post` value posts to: those of the first `mailto:` among its URIs that
/// names any, since the URIs are alternatives (RFC 2369 §3.4), its `cc` and `bcc` dropped for the
/// reason [`Unsubscribe::Mailto`] drops them. `NO` has no URI and so none.
fn posts_to(value: &str, limits: &Limits) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for uri in uris_of(value, limits) {
        let Some((scheme, rest)) = uri.split_once(':') else {
            continue;
        };
        if !scheme.eq_ignore_ascii_case("mailto") {
            continue;
        }
        let Ok(mailto) = MailtoUri::after_scheme(rest, limits) else {
            continue;
        };
        for to in mailto.to {
            if !out.iter().any(|kept| kept.eq_ignore_ascii_case(&to)) {
                out.push(to);
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

/// The methods `uris` offer, in order, duplicates removed.
///
/// With one-click on, the first `https:` URI is the one-click target (RFC 8058 §3.1 requires
/// exactly one); any other web link is still offered as a page.
fn methods(uris: &[String], one_click: bool, limits: &Limits) -> Vec<Unsubscribe> {
    let mut out: Vec<Unsubscribe> = Vec::new();
    let mut claimed = !one_click;
    for uri in uris {
        let Some(method) = method_of(uri, &mut claimed, limits) else {
            continue;
        };
        if !out.contains(&method) {
            out.push(method);
        }
    }
    out
}

/// What one URI offers. `claimed` is whether the one-click slot is already taken.
fn method_of(uri: &str, claimed: &mut bool, limits: &Limits) -> Option<Unsubscribe> {
    let (scheme, rest) = uri.split_once(':')?;
    match scheme.to_ascii_lowercase().as_str() {
        "mailto" => mailto(rest, limits).map(Unsubscribe::Mailto),
        "https" => {
            if !*claimed && let Ok(url) = uri.parse::<HttpsUrl>() {
                *claimed = true;
                return Some(Unsubscribe::OneClick { url });
            }
            web(uri)
        }
        "http" => web(uri),
        // `ftp:`, `javascript:`, `data:`, and anything else nobody should act on.
        _ => None,
    }
}

fn web(uri: &str) -> Option<Unsubscribe> {
    let url = url::Url::parse(uri).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(Unsubscribe::Web { url: url.into() })
}

/// The URIs in one `List-Unsubscribe` value, in order.
///
/// RFC 2369 puts each in angle brackets and says whitespace inside them is to be ignored, which
/// is what lets a long URL be folded. Text outside the brackets is comment. A value with no
/// brackets at all is read as a bare comma-separated list, which some senders write.
///
/// At most [`Limits::max_uris`] are read, and one longer than [`Limits::max_uri`] is skipped, so
/// the work and the memory do not grow with a hostile header.
fn uris_of(value: &str, limits: &Limits) -> Vec<String> {
    let strip = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
    let keep = |uri: &String| !uri.is_empty() && uri.len() <= limits.max_uri;
    if !value.contains('<') {
        return value
            .split(',')
            .take(limits.max_uris)
            .map(strip)
            .filter(keep)
            .collect();
    }
    let mut out = Vec::new();
    let mut rest = value;
    while out.len() < limits.max_uris
        && let Some((_, after)) = rest.split_once('<')
    {
        let Some((inside, tail)) = after.split_once('>') else {
            break;
        };
        let uri = strip(inside);
        if keep(&uri) {
            out.push(uri);
        }
        rest = tail;
    }
    out
}

/// The part of a `mailto:` URI after the scheme, as a message (RFC 6068 §2), when it names
/// somebody to send it to. Its `cc` and `bcc` are dropped (see [`Unsubscribe::Mailto`]).
fn mailto(rest: &str, limits: &Limits) -> Option<MailtoUri> {
    let mut read = MailtoUri::after_scheme(rest, limits).ok()?;
    if read.to.is_empty() {
        return None;
    }
    read.cc.clear();
    read.bcc.clear();
    Some(read)
}

/// `Description <id>` (RFC 2919 §2). The id is required; the description is not.
fn list_id(value: &str) -> Option<ListId> {
    let (before, after_open) = value.rsplit_once('<')?;
    let (inside, _) = after_open.split_once('>')?;
    let id: String = inside.chars().filter(|c| !c.is_whitespace()).collect();
    if id.is_empty() {
        return None;
    }
    let description = before.trim().trim_matches('"').trim().to_owned();
    Some(ListId {
        description: (!description.is_empty()).then_some(description),
        id,
    })
}
