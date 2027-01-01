//! Message content: who, what, and the bytes behind it.

use crate::blob_hash::BlobHash;
use crate::content_id::ContentId;
use crate::hue::Hue;
use crate::id::AccountId;
use crate::id::LabelId;
use crate::section::Section;
use crate::state::LabelOrigin;
use mime::Mime;
use serde::{Deserialize, Serialize};

pub use crate::address::Address;

/// A message body, which may not have been fetched yet.
///
/// Holds the *raw* bytes and no sanitized HTML. Sanitizer output is not persisted: an
/// `ammonia` upgrade would otherwise leave every previously-ingested message sanitized under
/// the old rules. `mail-app` sanitizes at render time and caches by policy version.
///
/// An enum rather than a struct with an optional `raw`, because **headers-without-body is a
/// normal state, not an error**. A POP3 first sync fetches headers with `TOP` before any body:
/// `RETR` marks a message read on the server, so retrieving 2372 messages to populate a list
/// view would mark the user's entire mailbox read in their webmail. IMAP does the same thing
/// for a different reason — envelopes first, bodies on demand.
///
/// Making it an `Option<BlobHash>` would let a caller reach for `raw` and get `None` without
/// having thought about which case it is in; this way the compiler asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Body {
    /// Headers fetched, body not yet retrieved.
    Absent,
    Present {
        /// What a person reads in the message, as plain text: its `text/plain` part, or the
        /// words of its HTML where it has no other. `None` when there are no words in it. What
        /// previews, search, rules, the junk filter and replies go by; the reader goes by `raw`.
        text: Option<String>,
        /// The full raw message, content-addressed on disk. The single source of truth: every
        /// rendering, re-parse and re-sanitize starts here.
        ///
        /// For a large IMAP message this is the message *as rebuilt from its parts*: every
        /// header and every text part exactly as sent, and each attachment left on the server
        /// present with its own headers and an empty body. Such an attachment is
        /// [`PartContent::Remote`] in [`crate::Message::attachments`], which is what says so.
        raw: BlobHash,
    },
}

impl Body {
    /// The raw blob, or `None` while only headers are held.
    pub fn raw(&self) -> Option<BlobHash> {
        match self {
            Body::Absent => None,
            Body::Present { raw, .. } => Some(*raw),
        }
    }

    /// What a person reads in it, as plain text; `None` when there is nothing, or it is not yet
    /// fetched.
    pub fn text(&self) -> Option<&str> {
        match self {
            Body::Absent => None,
            Body::Present { text, .. } => text.as_deref(),
        }
    }
}

/// Whether a part is offered as a download or referenced from the HTML body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Inline {
    Attached,
    /// Referenced by `cid:` from the HTML body. The `cid` is untrusted input from the
    /// message and is only ever matched against this list — never used to build a path.
    Embedded {
        cid: ContentId,
    },
}

/// One MIME part worth showing to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "AttachmentRow", into = "AttachmentRow")]
pub struct Attachment {
    pub name: String,
    /// The declared media type. Untrusted; never used to decide how to execute anything.
    pub mime: Mime,
    /// Decoded bytes when held; the server's figure for a part still on it, which for base64 is
    /// about a third more than the file will be.
    pub size: u64,
    pub content: PartContent,
    pub inline: Inline,
}

impl Attachment {
    /// The stored bytes, or `None` while the part is still on the server.
    pub fn blob(&self) -> Option<BlobHash> {
        match self.content {
            PartContent::Held(blob) => Some(blob),
            PartContent::Inside { .. } | PartContent::Remote { .. } => None,
        }
    }

    /// Whether its bytes can be had without the server: stored as a blob of their own, or inside
    /// the message's raw bytes.
    pub fn is_here(&self) -> bool {
        !matches!(self.content, PartContent::Remote { .. })
    }
}

/// Where an attachment's bytes are.
///
/// An enum for the reason [`Body`] is one: a part not yet downloaded is a normal state, and a
/// caller reaching for bytes should have to say what it does when there are none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartContent {
    /// Stored locally.
    Held(BlobHash),
    /// Not stored apart: it is the `index`th attachment of the message's raw bytes, as
    /// `mail_domain::mime` reads them, and is decoded from there when it is wanted. Costs nothing on disk
    /// beyond the message itself.
    Inside { index: u32 },
    /// Still on the server, as this IMAP section of the message (`"2"`, `"1.3"`). Fetched when
    /// it is opened or saved, and by a sync only for an account kept offline.
    Remote { section: Section },
}

/// [`Attachment`] as a stored JSON row.
///
/// Rows written before parts could be remote have `blob` and nothing else, and they must still
/// read: this is the one shape both kinds of row fit. `blob` wins when a row somehow has both.
#[derive(Serialize, Deserialize)]
struct AttachmentRow {
    name: String,
    #[serde(with = "crate::media_type")]
    mime: Mime,
    size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blob: Option<BlobHash>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_section: Option<String>,
    /// The part's place among the message's attachments, when it is kept only inside the raw
    /// message. Rows written before this have none, and read as they did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_raw: Option<u32>,
    inline: Inline,
}

impl From<AttachmentRow> for Attachment {
    fn from(row: AttachmentRow) -> Self {
        let content = match (row.blob, row.remote_section) {
            (Some(blob), _) => PartContent::Held(blob),
            (None, _) if row.in_raw.is_some() => PartContent::Inside {
                index: row.in_raw.unwrap_or_default(),
            },
            // A section that is not one is read as the empty one, like a row with neither: a
            // row that no longer parses would take its whole message with it.
            (None, Some(section)) => PartContent::Remote {
                section: section.parse().unwrap_or_default(),
            },
            // Neither: not a row this code ever wrote. An empty section fetches nothing and
            // fails loudly when asked to, which beats inventing a blob id that names nothing.
            (None, None) => PartContent::Remote {
                section: Section::root(),
            },
        };
        Attachment {
            name: row.name,
            mime: row.mime,
            size: row.size,
            content,
            inline: row.inline,
        }
    }
}

impl From<Attachment> for AttachmentRow {
    fn from(a: Attachment) -> Self {
        let (blob, remote_section, in_raw) = match a.content {
            PartContent::Held(blob) => (Some(blob), None, None),
            PartContent::Inside { index } => (None, None, Some(index)),
            PartContent::Remote { section } => (None, Some(section.into()), None),
        };
        AttachmentRow {
            name: a.name,
            mime: a.mime,
            size: a.size,
            blob,
            remote_section,
            in_raw,
            inline: a.inline,
        }
    }
}

/// A flat label. Nested labels are a non-goal in v1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: LabelId,
    pub account: AccountId,
    pub name: String,
    /// The colour the person gave it, or `None` to let the UI choose.
    pub color: Option<Hue>,
    pub origin: LabelOrigin,
}

/// An allowlist, and the security boundary of the reader. The media type in the message is
/// attacker-controlled, and `data:text/html` in an `href` is script execution; echoing the
/// declared type would hand that straight through. Only these are emitted, and anything else
/// keeps its `cid:` and renders broken.
///
/// `image/svg+xml` is deliberately absent. An SVG is a document that can carry script, and
/// while `<img src>` does not execute it, nothing here guarantees the reference came from an
/// `<img>` — the sanitizer permits `cid:` wherever a URL is allowed.
const EMBEDDABLE: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// The allowlist's spelling of `declared`, when a reader will embed it.
///
/// The message's own spelling is attacker-controlled. Callers emit this string
/// and never the one from the part, so the `data:` writer and the block parser
/// cross the boundary in the same place.
pub fn embeddable(declared: &Mime) -> Option<&'static str> {
    EMBEDDABLE
        .iter()
        .copied()
        .find(|known| *known == declared.essence_str())
}
