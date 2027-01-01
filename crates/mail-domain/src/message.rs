//! Messages, threads, and the derivation between them.

use crate::address::EmailAddress;
use crate::content::{Address, Attachment, Body};
use crate::hue::Hue;
use crate::id::AccountId;
use crate::id::{LabelId, MessageId, ThreadId};
use crate::message_id::RfcMessageId;
use crate::state::{
    Attachments, FollowUp, MailboxRole, MailboxSet, Mute, Pin, ReadState, ReplyMarks, Snooze, Star,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// How we recognise the *same* message arriving again under a different [`crate::RemoteRef`].
///
/// Deduplication key, not an address. Two `RemoteRef`s with one `MessageKey` are one message
/// in two mailboxes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum MessageKey {
    /// The `Message-ID` header, normalized: angle brackets stripped, ASCII-lowercased.
    Rfc(RfcMessageId),
    /// `X-GM-MSGID`. Stable across mailboxes on Gmail, which is exactly the case
    /// [`crate::RemoteRef`] cannot express.
    Gmail(u64),
    /// No usable `Message-ID`: a digest of date, from, subject and the first bytes of the
    /// body. Mail in the wild is frequently this broken.
    ///
    /// Persisted as 64 hex characters rather than a 32-element JSON array, which would cost
    /// ~100 bytes per key and be unreadable in a SQLite browser.
    Synthetic(#[serde(with = "hex32")] [u8; 32]),
}

/// Serde helper: a 32-byte digest as lowercase hex.
mod hex32 {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8; 32], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 32], D::Error> {
        let text = String::deserialize(d)?;
        let raw = text.as_bytes();
        if raw.len() != 64 {
            return Err(D::Error::custom(format!(
                "expected 64 hex characters, got {}",
                raw.len()
            )));
        }
        let mut out = [0u8; 32];
        hex::decode_to_slice(raw, &mut out).map_err(|_| D::Error::custom("not a hex digit"))?;
        Ok(out)
    }
}

/// One message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    pub thread: ThreadId,
    pub account: AccountId,
    pub key: MessageKey,
    pub date: Timestamp,
    /// Who sent it. Absent when the message names no usable sender, which mail in the wild
    /// sometimes does; a draft or an identity always has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Address>,
    /// The `Reply-To` header; empty when the sender omitted it, in which case a reply goes to
    /// `from`.
    ///
    /// Load-bearing, not decoration: mailing lists and no-reply senders redirect replies here.
    /// A client that ignores it sends every list reply to the wrong address.
    #[serde(default)]
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    /// The `In-Reply-To` header, normalized like [`MessageKey::Rfc`].
    pub in_reply_to: Option<RfcMessageId>,
    /// The `References` header, oldest first, normalized like [`MessageKey::Rfc`].
    pub references: Vec<RfcMessageId>,
    /// This message's own `Message-ID`. Absent when the sender omitted it.
    pub rfc_message_id: Option<RfcMessageId>,
    pub read: ReadState,
    pub star: Star,
    /// The flag's colour, which means something only while the message is starred. Added
    /// after the first release, so a message written before it reads back red, which is what a
    /// flag with no colour is.
    #[serde(default)]
    pub flag: Hue,
    /// Whether it has been replied to or forwarded, here or in another program.
    #[serde(default, skip_serializing_if = "ReplyMarks::is_empty")]
    pub marks: ReplyMarks,
    /// A single role: an individual message really is in one place.
    pub mailbox: MailboxRole,
    pub labels: Vec<LabelId>,
    pub body: Body,
    pub attachments: Vec<Attachment>,
}

/// The row shown in a list. Every field marked derived is a function of the thread's
/// messages; see [`ThreadSummary::derive`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSummary {
    pub id: ThreadId,
    pub account: AccountId,
    /// Derived: the subject of the oldest message, with reply prefixes intact.
    pub subject: String,
    /// Derived: a preview of the newest message.
    pub snippet: String,
    /// Derived: the sender of the newest message, absent when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Address>,
    /// Derived: everyone who appeared as a sender, oldest first, deduplicated.
    pub participants: Vec<Address>,
    /// Derived: everyone addressed on any message — `To` and `Cc` — oldest first,
    /// deduplicated.
    ///
    /// `Bcc` is deliberately excluded. A blind copy is not a fact about the thread that its
    /// other readers share, and surfacing it in a list row would leak it.
    #[serde(default)]
    pub recipients: Vec<Address>,
    /// Derived: the newest message's date.
    pub last_date: Timestamp,
    pub message_count: u32,
    /// Derived: `Unread` if *any* message is unread.
    pub read: ReadState,
    /// Derived: `Starred` if *any* message is starred.
    pub star: Star,
    /// Derived: the flag colour of the newest starred message, red when none is. Added after
    /// the first release, so a summary written before it reads back red.
    #[serde(default)]
    pub flag: Hue,
    /// Derived: the reply marks of the newest message that has any.
    #[serde(default, skip_serializing_if = "ReplyMarks::is_empty")]
    pub marks: ReplyMarks,
    /// Derived: the union over messages. A thread is not in one place.
    pub mailboxes: MailboxSet,
    /// Derived: the union over messages, deduplicated.
    pub labels: Vec<LabelId>,
    /// Derived: the files attached across messages. An image the HTML body embeds by `cid:` is
    /// part of the message, not a file sent with it, and is not counted.
    pub attachments: Attachments,
    /// Thread-level, not derived: set by the user.
    pub snooze: Snooze,
    /// Thread-level, not derived: set by the user.
    pub pin: Pin,
    /// Thread-level, not derived: set by the user. Added after the first release, so a
    /// summary written before it reads back unmuted, which is what it was.
    #[serde(default)]
    pub mute: Mute,
    /// Thread-level, not derived: set by the user, and moved on by the runtime when it comes
    /// due. Added after the first release, so a summary written before it reads back with no
    /// reminder, which is what it had.
    #[serde(default)]
    pub follow_up: FollowUp,
}

impl ThreadSummary {
    /// Recompute every derived field from the thread's messages.
    ///
    /// Named and public because applying an [`crate::Op`] to a [`crate::Target::Threads`]
    /// fans out to each message and then has to rebuild the summary — so an op needs the
    /// thread *and* its messages, not "a loaded row".
    ///
    /// `messages` must be non-empty and must all belong to `id`. `snooze`, `pin`, `mute` and
    /// `follow_up` are carried through unchanged because they are thread-level user state.
    pub fn derive(
        id: ThreadId,
        messages: &[Message],
        snooze: Snooze,
        pin: Pin,
        mute: Mute,
        follow_up: FollowUp,
    ) -> ThreadSummary {
        // Caller invariant: an empty thread is programmer error,
        // not malformed mail. There is no honest summary for it -- subject, sender, date and
        // account would all have to be invented, and a fabricated row is worse in every list
        // than a loud failure at the call site that produced it.
        assert!(
            !messages.is_empty(),
            "ThreadSummary::derive requires at least one message; a thread with none has no \
             subject, sender or date to derive"
        );

        // Oldest first, ties broken by position in `messages`, so that every derived field is
        // a total, stable function of the input: two messages stamped with the same second
        // must not reorder the participant list between two calls.
        let mut order: Vec<&Message> = messages.iter().collect();
        order.sort_by_key(|m| m.date);
        let oldest = order[0]; // non-empty: asserted above
        let newest = order[order.len() - 1]; // non-empty: asserted above

        let mut participants: Vec<Address> = Vec::new();
        let mut seen: Vec<EmailAddress> = Vec::new();
        let mut recipients: Vec<Address> = Vec::new();
        let mut seen_rcpt: Vec<EmailAddress> = Vec::new();
        let mut labels: Vec<LabelId> = Vec::new();
        let mut read = ReadState::Read;
        let mut star = Star::Unstarred;
        let mut flag = Hue::Red;
        let mut marks = ReplyMarks::empty();
        let mut attachments: usize = 0;

        for m in &order {
            // Addresses are compared case-insensitively: `Ada@Example.com` and
            // `ada@example.com` are one participant, and the first spelling seen wins because
            // it carries the display name the sender used first.
            if let Some(from) = &m.from {
                let key = from.email.clone();
                if !seen.contains(&key) {
                    seen.push(key);
                    participants.push(from.clone());
                }
            }
            // To and Cc only. Bcc stays out: see the field's doc comment.
            for addr in m.to.iter().chain(m.cc.iter()) {
                let key = addr.email.clone();
                if !seen_rcpt.contains(&key) {
                    seen_rcpt.push(key);
                    recipients.push(addr.clone());
                }
            }
            for label in &m.labels {
                if !labels.contains(label) {
                    labels.push(*label);
                }
            }
            if m.read == ReadState::Unread {
                read = ReadState::Unread;
            }
            // Oldest first, so the newest starred message's colour is the one left standing.
            if m.star == Star::Starred {
                star = Star::Starred;
                flag = m.flag;
            }
            // Likewise the newest marked message's marks.
            if !m.marks.is_empty() {
                marks = m.marks;
            }
            // Files, not the images an HTML body embeds: a paperclip on every newsletter would be
            // a paperclip nobody could find a file behind.
            let files = m
                .attachments
                .iter()
                .filter(|a| a.inline == crate::content::Inline::Attached)
                .count();
            attachments = attachments.saturating_add(files);
        }

        ThreadSummary {
            id,
            // Every message of a thread belongs to one account; threads are not merged across
            // accounts in v1.
            account: newest.account.clone(),
            subject: oldest.subject.clone(),
            snippet: snippet_of(newest.body.text()),
            from: newest.from.clone(),
            participants,
            recipients,
            last_date: newest.date,
            message_count: u32::try_from(messages.len()).unwrap_or(u32::MAX),
            read,
            star,
            flag,
            marks,
            mailboxes: order.iter().map(|m| m.mailbox).collect(),
            labels,
            attachments: Attachments::of(u32::try_from(attachments).unwrap_or(u32::MAX)),
            snooze,
            pin,
            mute,
            follow_up,
        }
    }
}

/// What the list sorts a conversation by beyond its summary, every one decided by the newest
/// message, as the summary's sender and date are: a conversation is where its latest mail left
/// it, so its row sorts by what that mail says, how it names its sender and how large it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortFacts {
    /// The newest message's subject as threading compares subjects
    /// ([`crate::threading::sort_subject`]).
    pub subject: String,
    /// The newest message's sender as a row names it, lowercased; empty for none, which sorts
    /// before every named sender.
    pub sender: String,
    /// The newest message's bytes: its text and every part it carries ([`Message::size`]).
    pub size: u64,
}

impl SortFacts {
    /// The facts of a thread of `messages`, or `None` for no messages. The newest is the one
    /// [`ThreadSummary::derive`] takes: the latest date, and of two at that date the later in
    /// `messages`.
    pub fn of(messages: &[Message]) -> Option<SortFacts> {
        let newest = messages.iter().max_by_key(|m| m.date)?;
        Some(SortFacts {
            subject: crate::threading::sort_subject(&newest.subject),
            sender: newest
                .from
                .as_ref()
                .map_or_else(String::new, |from| from.shown().to_lowercase()),
            size: newest.size(),
        })
    }
}

impl Message {
    /// How large the message is, as the list sorts by it: the bytes of its text, and each part
    /// it carries at the size the part says, whether held or still on the server.
    ///
    /// Not the raw message's bytes. Those are a blob only the SQLite store holds, absent for a
    /// header fetch, and short by every attachment a large IMAP message left on the server; this
    /// is the same in both stores and in SQL (migration 0041).
    pub fn size(&self) -> u64 {
        crate::filter::message_size(self)
    }
}

/// The most characters a snippet may hold. Enough for two lines in a list row; short enough
/// that a summary stays cheap to store beside every thread.
const SNIPPET_CHARS: usize = 140;

/// The preview rule, in one place so it is documented rather than folded into `derive`.
///
/// Every run of whitespace -- spaces, tabs, the newlines of a quoted reply -- collapses to a
/// single space, leading and trailing whitespace is dropped, and the result is cut to the
/// first [`SNIPPET_CHARS`] characters (`char`s, never bytes, so the cut cannot split a
/// multi-byte character). No ellipsis is appended: whether a truncated preview ends in one is
/// the renderer's decision, and baking it in would make the stored snippet lie about its own
/// length. A message with no words yields an empty snippet.
///
/// Character references (`&#847;`) are read, since some senders make their plain text from HTML
/// and leave them in, and a word of nothing but invisible characters is dropped: a sender pads a
/// preview with those to keep the rest of the message out of it.
pub fn snippet_of(text: Option<&str>) -> String {
    let Some(text) = text else {
        return String::new();
    };

    let mut out = String::new();
    let mut taken = 0usize;
    let text = characters(text);
    for word in text
        .split_whitespace()
        .filter(|word| !word.chars().all(invisible))
    {
        if taken == SNIPPET_CHARS {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
            taken += 1;
        }
        for ch in word.chars() {
            if taken == SNIPPET_CHARS {
                break;
            }
            out.push(ch);
            taken += 1;
        }
    }
    // Only ever one, from the separator pushed just as the budget ran out.
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// The longest character reference read, without its `&` and `;`.
const REFERENCE_MOST: usize = 8;

/// `text` with the character references in it read: the numbered ones, and the few names a sender
/// leaves in plain text. Anything else after an `&` stays as it is, but for a numbered one the
/// end of `text` cut short, which is dropped.
fn characters(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let name = after
            .bytes()
            .take(REFERENCE_MOST + 1)
            .position(|b| b == b';')
            .map(|end| &after[..end]);
        match name.and_then(|name| Some((name, character(name)?))) {
            Some((name, character)) => {
                out.push(character);
                rest = &after[name.len() + 1..];
            }
            None if after.starts_with('#') && after.len() <= REFERENCE_MOST => rest = "",
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The character a reference names: `#847`, `#x34F`, `nbsp`.
fn character(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return char::from_u32(code.ok()?);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "shy" => '\u{ad}',
        "zwnj" => '\u{200c}',
        "zwj" => '\u{200d}',
        _ => return None,
    })
}

/// Whether nothing is drawn for `c`: the joiners, soft hyphen and zero-width spaces previews are
/// padded with.
fn invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{2060}'..='\u{2064}' | '\u{feff}')
}

/// A conversation and the messages in it, newest last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub summary: ThreadSummary,
    pub messages: Vec<MessageId>,
}
