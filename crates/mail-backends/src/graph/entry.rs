//! A message as Graph describes one in JSON, as the header block a parser reads and the flags the
//! store keeps.

use crate::{Bytes, Message, Seen};
use base64::Engine as _;
use jiff::Timestamp;
use mail_domain::{ReadState, RemoteRef, Star, mailing_list};
use serde_json::Value;

/// What a delta asks for about each message.
pub(super) const SELECT: &str = "internetMessageId,receivedDateTime,sentDateTime,isRead,flag,\
    parentFolderId,subject,from,toRecipients,ccRecipients,hasAttachments,conversationId,\
    bodyPreview";

/// MAPI properties that come with each message: its size, and the two threading headers Graph
/// has no property for.
const SIZE_TAG: u32 = 0x0E08;
const IN_REPLY_TO_TAG: u32 = 0x1042;
const REFERENCES_TAG: u32 = 0x1039;
pub(super) const EXPAND: &str = "singleValueExtendedProperties($filter=id eq 'Integer 0x0E08' or \
    id eq 'String 0x1042' or id eq 'String 0x1039')";

/// What an entry of a delta, a search or a `GET` says about a message.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Described {
    /// Its header, written from the entry's properties.
    headers: Vec<u8>,
    read: ReadState,
    star: Star,
    /// `PidTagMessageSize`, where the entry has it.
    size: Option<u64>,
}

/// Whether `item` describes a message whole. A delta gives only what changed of one it has named
/// before, and what such an entry leaves out is unsaid, not empty.
pub(super) fn whole(item: &Value) -> bool {
    ["receivedDateTime", "isRead", "flag"]
        .iter()
        .all(|name| item.get(name).is_some())
}

/// The state an entry that is not [`whole`] says of the message at `remote`, when it says both
/// whether it is read and whether it is flagged.
pub(super) fn state(remote: RemoteRef, item: &Value) -> Option<Seen> {
    (item.get("isRead").is_some() && item.get("flag").is_some()).then(|| {
        let (read, star) = flags(item);
        seen(remote, read, star)
    })
}

/// What Graph says of a message it has. Its colour, its marks, its labels and its filing it says
/// nothing of.
fn seen(remote: RemoteRef, read: ReadState, star: Star) -> Seen {
    Seen {
        remote,
        read,
        star,
        hue: None,
        // A message here has no plain field for them.
        marks: Vec::new(),
        labels: None,
        role: None,
        thread: None,
    }
}

/// The message `item` describes, at `remote`.
///
/// Its colour and labels are unsaid: Graph's flag has no colour, and the labels stay here (see
/// [`super`]). So is its filing, which is the folder it is in.
pub(super) fn message(remote: RemoteRef, item: &Value) -> Message {
    let Described {
        headers,
        read,
        star,
        size,
    } = describe(item);
    Message {
        bytes: Bytes::Headers(headers),
        seen: Some(seen(remote.clone(), read, star)),
        remote,
        size,
    }
}

/// Read one entry.
fn describe(item: &Value) -> Described {
    let text = |name: &str| item.get(name).and_then(Value::as_str);
    let property = |tag: u32| property(item, tag);

    let mut h = String::new();
    if let Some(from) = item.get("from") {
        header(&mut h, "From", &recipients(std::slice::from_ref(from)));
    }
    for (name, field) in [("To", "toRecipients"), ("Cc", "ccRecipients")] {
        let list = item
            .get(field)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            // a field that is no list has no items
            .unwrap_or_default();
        if !list.is_empty() {
            header(&mut h, name, &recipients(list));
        }
    }
    if let Some(subject) = text("subject") {
        header(&mut h, "Subject", &encoded(subject));
    }
    let date = text("sentDateTime")
        .or_else(|| text("receivedDateTime"))
        // a date that does not parse is no date
        .and_then(|d| d.parse::<Timestamp>().ok());
    if let Some(date) = date
        && let Ok(written) = jiff::fmt::rfc2822::to_string(&date.to_zoned(jiff::tz::TimeZone::UTC))
    {
        header(&mut h, "Date", &written);
    }
    if let Some(id) = text("internetMessageId") {
        header(&mut h, "Message-ID", id);
    }
    if let Some(parent) = property(IN_REPLY_TO_TAG) {
        header(&mut h, "In-Reply-To", parent);
    }
    if let Some(references) = property(REFERENCES_TAG) {
        header(&mut h, "References", references);
    }
    // The message's own headers are not asked for: what the block lacks says nothing.
    header(&mut h, mailing_list::PARTIAL_HEADERS, "yes");
    h.push_str("\r\n");

    let (read, star) = flags(item);
    let size = property(SIZE_TAG)
        // a size that is no number is unknown
        .and_then(|s| s.trim().parse().ok());
    Described {
        headers: h.into_bytes(),
        read,
        star,
        size,
    }
}

/// Whether a delta entry is read, and whether it is flagged.
fn flags(item: &Value) -> (ReadState, Star) {
    let read = match item.get("isRead").and_then(Value::as_bool) {
        Some(true) => ReadState::Read,
        _ => ReadState::Unread,
    };
    let star = match item
        .get("flag")
        .and_then(|f| f.get("flagStatus"))
        .and_then(Value::as_str)
    {
        Some("flagged") => Star::Starred,
        _ => Star::Unstarred,
    };
    (read, star)
}

/// The value of the extended property with `tag` on a delta entry.
fn property(item: &Value, tag: u32) -> Option<&str> {
    item.get("singleValueExtendedProperties")?
        .as_array()?
        .iter()
        .find(|p| {
            p.get("id")
                .and_then(Value::as_str)
                .and_then(property_tag)
                .is_some_and(|t| t == tag)
        })?
        .get("value")?
        .as_str()
}

/// The tag of an extended property's id: `Integer 0x0E08` and `Integer 0xe08` are both 0x0E08.
fn property_tag(id: &str) -> Option<u32> {
    let hex = id.split_whitespace().nth(1)?;
    let hex = hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X"))?;
    // Digits only: `from_str_radix` would also take a sign.
    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    // a tag that is no hexadecimal number is none
    u32::from_str_radix(hex, 16).ok()
}

fn header(out: &mut String, name: &str, value: &str) {
    // A line break in a value would start a header of the sender's choosing.
    let value: String = value
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    out.push_str(name);
    out.push_str(": ");
    out.push_str(&value);
    out.push_str("\r\n");
}

/// Graph's recipients as an address list.
fn recipients(list: &[Value]) -> String {
    list.iter()
        .filter_map(|r| {
            let email = r.get("emailAddress")?;
            let address = email.get("address").and_then(Value::as_str)?;
            if address.is_empty() {
                return None;
            }
            Some(
                match email
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty() && *n != address)
                {
                    Some(name) => format!("{} <{address}>", display_name(name)),
                    None => address.to_owned(),
                },
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A display name as a phrase: quoted where it is ASCII, encoded (RFC 2047) where it is not.
fn display_name(name: &str) -> String {
    if name.is_ascii() {
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        encoded(name)
    }
}

/// `text` as RFC 2047 encoded words where it is not ASCII, and as itself where it is.
fn encoded(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    // Encoded words of at most 45 bytes of text each, so none passes 75 characters, split on
    // character boundaries so no word ends in half a character.
    let mut words = Vec::new();
    let mut start = 0;
    let mut end = 0;
    for (at, c) in text.char_indices() {
        if at + c.len_utf8() - start > 45 {
            words.push(&text[start..end]);
            start = end;
        }
        end = at + c.len_utf8();
    }
    words.push(&text[start..end]);
    words
        .into_iter()
        .map(|w| {
            format!(
                "=?UTF-8?B?{}?=",
                base64::engine::general_purpose::STANDARD.encode(w)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_delta_entry_becomes_a_header_block_a_parser_reads() {
        let item = json!({
            "id": "AAMk1",
            "internetMessageId": "<m1@example.test>",
            "sentDateTime": "2026-09-20T08:30:00Z",
            "isRead": true,
            "flag": { "flagStatus": "flagged" },
            "subject": "Quarterly numbers",
            "from": { "emailAddress": { "name": "Ada \"the\" Analyst", "address": "ada@example.test" } },
            "toRecipients": [
                { "emailAddress": { "name": "Me", "address": "me@example.test" } },
                { "emailAddress": { "address": "bob@example.test" } }
            ],
            "ccRecipients": [],
            "singleValueExtendedProperties": [
                { "id": "Integer 0xe08", "value": "2048" },
                { "id": "String 0x1042", "value": "<parent@example.test>" },
                { "id": "String 0x1039", "value": "<root@example.test> <parent@example.test>" }
            ]
        });
        let described = describe(&item);
        assert_eq!(described.read, ReadState::Read);
        assert_eq!(described.star, Star::Starred);
        assert_eq!(described.size, Some(2048));
        let parsed = mail_domain::mime::parse(&described.headers).unwrap();
        assert_eq!(parsed.subject, "Quarterly numbers");
        assert_eq!(
            parsed.rfc_message_id.as_ref().map(|id| id.as_str()),
            Some("m1@example.test")
        );
        assert_eq!(
            parsed.in_reply_to.as_ref().map(|id| id.as_str()),
            Some("parent@example.test")
        );
        assert_eq!(parsed.references.len(), 2);
        assert_eq!(parsed.from.unwrap().email, "ada@example.test");
        assert_eq!(parsed.to.len(), 2);
        assert!(parsed.date.is_some());
    }

    #[test]
    fn a_subject_that_is_not_ascii_survives_the_header() {
        let item = json!({
            "id": "x",
            "subject": "會議記錄：第三季的預算與人事安排，請在週五前回覆",
            "from": { "emailAddress": { "name": "陳小姐", "address": "chen@example.test" } },
        });
        let parsed = mail_domain::mime::parse(&describe(&item).headers).unwrap();
        assert_eq!(
            parsed.subject,
            "會議記錄：第三季的預算與人事安排，請在週五前回覆"
        );
        assert_eq!(parsed.from.unwrap().name.as_deref(), Some("陳小姐"));
    }

    #[test]
    fn a_line_break_in_a_property_cannot_start_a_header() {
        let item = json!({ "id": "x", "subject": "hi\r\nBcc: eve@example.test" });
        let text = String::from_utf8(describe(&item).headers).unwrap();
        assert!(!text.contains("\r\nBcc:"), "{text}");
    }

    #[test]
    fn an_entry_does_not_say_whether_it_came_through_a_list() {
        let block = describe(&json!({ "id": "x" })).headers;
        assert_eq!(
            mail_domain::Via::of_headers(&block),
            mail_domain::Via::Unknown
        );
    }

    #[test]
    fn a_message_with_no_size_says_so() {
        assert_eq!(describe(&json!({ "id": "x" })).size, None);
    }

    #[test]
    fn property_ids_are_read_whatever_their_spelling() {
        assert_eq!(property_tag("Integer 0x0E08"), Some(0x0E08));
        assert_eq!(property_tag("Integer 0xe08"), Some(0x0E08));
        assert_eq!(property_tag("String 0x1042"), Some(0x1042));
        assert_eq!(property_tag("nonsense"), None);
    }
}
