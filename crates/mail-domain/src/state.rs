//! Closed vocabulary for mail state. No `bool` fields: a named variant documents meaning at
//! the use site and makes the illegal combinations unrepresentable.

use jiff::Timestamp;
use serde::{Deserialize, Serialize, Serializer, de::Deserializer};

/// The six special-use roles. Deliberately closed: any other server folder becomes a
/// [`crate::LabelOrigin::Provider`] label rather than a new role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailboxRole {
    Inbox,
    Archive,
    Sent,
    Drafts,
    Trash,
    Spam,
}

impl MailboxRole {
    /// Every role, in display order.
    pub const ALL: [MailboxRole; 6] = [
        MailboxRole::Inbox,
        MailboxRole::Archive,
        MailboxRole::Sent,
        MailboxRole::Drafts,
        MailboxRole::Trash,
        MailboxRole::Spam,
    ];

    /// The role's word: the name serde writes, the one the search language and the CLI use.
    pub const fn as_str(self) -> &'static str {
        match self {
            MailboxRole::Inbox => "inbox",
            MailboxRole::Archive => "archive",
            MailboxRole::Sent => "sent",
            MailboxRole::Drafts => "drafts",
            MailboxRole::Trash => "trash",
            MailboxRole::Spam => "spam",
        }
    }

    const fn bit(self) -> u8 {
        1 << (self as u8)
    }

    /// The role a folder of this name plays, where the name is one clients agree on.
    ///
    /// The one place a folder's name is read for its role, for the places that have no server
    /// to say (an archive on disk, an import). Only the last segment is read, so
    /// `[Gmail]/Sent Mail` and `Sent` agree. Case and the difference between a space, a hyphen
    /// and nothing are ignored: `Junk E-mail`, `junk-email`.
    pub fn from_folder_name(name: &str) -> Option<MailboxRole> {
        let last = name.rsplit(['/', '.']).next().unwrap_or(name);
        let folded: String = last
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        Some(match folded.as_str() {
            "inbox" => MailboxRole::Inbox,
            "sent" | "sentitems" | "sentmessages" | "sentmail" => MailboxRole::Sent,
            "drafts" | "draft" => MailboxRole::Drafts,
            "trash" | "deleted" | "deleteditems" | "deletedmessages" | "bin" => MailboxRole::Trash,
            "junk" | "spam" | "junkemail" | "junkmail" | "bulkmail" => MailboxRole::Spam,
            "archive" | "archives" | "allmail" => MailboxRole::Archive,
            _ => return None,
        })
    }
}

impl std::fmt::Display for MailboxRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A role read from what a person types, ignoring case.
///
/// Accepts the words other mail clients use for the same place (`all`, `draft`, `junk`, `bin`,
/// `deleted`) as well as the canonical ones, so a search says what the reader means.
impl std::str::FromStr for MailboxRole {
    type Err = ();

    fn from_str(word: &str) -> Result<Self, ()> {
        Ok(match word.to_ascii_lowercase().as_str() {
            "inbox" => MailboxRole::Inbox,
            "archive" | "all" => MailboxRole::Archive,
            "sent" => MailboxRole::Sent,
            "drafts" | "draft" => MailboxRole::Drafts,
            "spam" | "junk" => MailboxRole::Spam,
            "trash" | "bin" | "deleted" => MailboxRole::Trash,
            _ => return Err(()),
        })
    }
}

/// The set of roles a thread spans.
///
/// A thread is not in one place: on Gmail a conversation you replied to has messages in
/// `Inbox` *and* `Sent` at the same time, and collapsing that to a single role files the
/// thread in the wrong list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct MailboxSet(u8);

impl MailboxSet {
    /// The empty set.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// A set holding exactly one role.
    pub const fn only(role: MailboxRole) -> Self {
        Self(role.bit())
    }

    /// Whether `role` is present.
    pub const fn contains(self, role: MailboxRole) -> bool {
        self.0 & role.bit() != 0
    }

    /// This set with `role` added.
    pub const fn with(self, role: MailboxRole) -> Self {
        Self(self.0 | role.bit())
    }

    /// This set with `role` removed.
    pub const fn without(self, role: MailboxRole) -> Self {
        Self(self.0 & !role.bit())
    }

    /// The union of two sets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether no role is present.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The roles present, in [`MailboxRole::ALL`] order.
    pub fn iter(self) -> impl Iterator<Item = MailboxRole> {
        MailboxRole::ALL
            .into_iter()
            .filter(move |r| self.contains(*r))
    }
}

impl FromIterator<MailboxRole> for MailboxSet {
    fn from_iter<I: IntoIterator<Item = MailboxRole>>(iter: I) -> Self {
        iter.into_iter().fold(Self::empty(), Self::with)
    }
}

// Persisted as a list of role names, never as the bitmask. The bit positions are an
// implementation detail; a magic number in SQLite would be a schema we could not read.
impl Serialize for MailboxSet {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.iter().collect::<Vec<_>>().serialize(s)
    }
}

impl<'de> Deserialize<'de> for MailboxSet {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Vec::<MailboxRole>::deserialize(d)?.into_iter().collect())
    }
}

/// Whether a message has been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadState {
    #[default]
    Unread,
    Read,
}

/// Whether a message is starred (`\Flagged` on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Star {
    #[default]
    Unstarred,
    Starred,
}

/// Something done in answer to a message: what a row and the reader mark it with. On the wire,
/// IMAP's `\Answered` and `$Forwarded`, JMAP's `$answered` and `$forwarded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyMark {
    Replied,
    Forwarded,
}

impl ReplyMark {
    /// Both marks, in display order.
    pub const ALL: [ReplyMark; 2] = [ReplyMark::Replied, ReplyMark::Forwarded];

    const fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// The reply marks on a message: neither, either or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct ReplyMarks(u8);

impl ReplyMarks {
    /// No mark.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Whether `mark` is present.
    pub const fn contains(self, mark: ReplyMark) -> bool {
        self.0 & mark.bit() != 0
    }

    /// These marks with `mark` added.
    pub const fn with(self, mark: ReplyMark) -> Self {
        Self(self.0 | mark.bit())
    }

    /// These marks with `mark` removed.
    pub const fn without(self, mark: ReplyMark) -> Self {
        Self(self.0 & !mark.bit())
    }

    /// These marks with `mark` present or not, as `membership` says.
    pub const fn set(self, mark: ReplyMark, membership: Membership) -> Self {
        match membership {
            Membership::In => self.with(mark),
            Membership::Out => self.without(mark),
        }
    }

    /// Whether no mark is present.
    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    /// The marks present, in [`ReplyMark::ALL`] order.
    pub fn iter(self) -> impl Iterator<Item = ReplyMark> {
        ReplyMark::ALL
            .into_iter()
            .filter(move |mark| self.contains(*mark))
    }
}

impl FromIterator<ReplyMark> for ReplyMarks {
    fn from_iter<I: IntoIterator<Item = ReplyMark>>(iter: I) -> Self {
        iter.into_iter().fold(Self::empty(), Self::with)
    }
}

// Persisted as a list of names, as `MailboxSet` is.
impl Serialize for ReplyMarks {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.iter().collect::<Vec<_>>().serialize(s)
    }
}

impl<'de> Deserialize<'de> for ReplyMarks {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Vec::<ReplyMark>::deserialize(d)?.into_iter().collect())
    }
}

/// Whether a message is reported as phishing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Report {
    Phishing,
    /// Not reported: a report taken back, or never made.
    Withdrawn,
}

/// The membership a queued keyword has when none is written: added.
pub(crate) fn added() -> Membership {
    Membership::In
}

/// Whether `membership` is the one left unwritten ([`added`]).
pub(crate) fn is_added(membership: &Membership) -> bool {
    *membership == Membership::In
}

/// Which way a label assignment moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Membership {
    In,
    Out,
}

impl Membership {
    /// The opposite membership.
    pub const fn flip(self) -> Self {
        match self {
            Membership::In => Membership::Out,
            Membership::Out => Membership::In,
        }
    }
}

/// Attachment presence. `Present { count: 0 }` is unrepresentable by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Attachments {
    #[default]
    None,
    Present {
        count: u32,
    },
}

impl Attachments {
    /// Presence for a given count, collapsing zero to [`Attachments::None`].
    pub const fn of(count: u32) -> Self {
        if count == 0 {
            Attachments::None
        } else {
            Attachments::Present { count }
        }
    }
}

/// Manual ordering within a list. `Rank` is sparse so a reorder rewrites one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Pin {
    #[default]
    Unpinned,
    Rank(i64),
}

/// Whether a thread is hidden until a future instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Snooze {
    #[default]
    Inactive,
    Until(Timestamp),
}

/// Whether new mail in a conversation is kept out of the way.
///
/// A muted conversation's replies arrive read and archived rather than in the inbox. It is this
/// client's own state, like [`Snooze`] and [`Pin`]: no server has a word for it, so nothing is
/// sent when it changes, and what reaches the server is only what it does to each arriving
/// message.
///
/// `Default` is meaningful here, and it is `Unmuted`: every conversation starts unmuted, a
/// conversation stored before muting existed was unmuted, and a thread row or summary written
/// without the field therefore reads back as exactly what it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mute {
    #[default]
    Unmuted,
    Muted,
}

/// Whether the user asked to be reminded if nobody answers a conversation, and where that stands.
///
/// This client's own state, like [`Snooze`]: no server has a word for it, so nothing is sent when
/// it changes. A reminder carries two instants. `at` is when it comes due; `set` is when it was
/// asked for, which is what "a reply arrived" is measured from — a message from someone else
/// dated after `set` is an answer, one dated before it is what the user was answering.
///
/// It has three states rather than two because coming due is a decision, not a clock reading.
/// Whether anyone replied depends on the conversation's messages and the user's own addresses,
/// neither of which a query over the summary can see, so the runtime decides once, at `at`: a
/// reply clears the reminder, no reply moves it to [`FollowUp::Returned`]. That transition is
/// also what makes the notification fire once — at the moment it happens, whether mailo was
/// running at `at` or catches up at the next launch — and what the list reads to show the
/// conversation back on top, marked "No reply yet".
///
/// `Default` is meaningful, and it is `Inactive`: every conversation starts with no reminder, and
/// one stored before reminders existed had none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum FollowUp {
    #[default]
    Inactive,
    /// Waiting: if nobody else has written by `at`, the conversation comes back.
    Until { at: Timestamp, set: Timestamp },
    /// Came due at `at` with no reply since `set`: back on top of the inbox until someone answers
    /// or the user lets it go.
    Returned { at: Timestamp, set: Timestamp },
}

/// Where a label came from, which decides whether the user may rename or delete it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelOrigin {
    /// Created here by the user.
    User,
    /// Mirrors something the server owns: an IMAP folder, a Gmail category.
    Provider,
}

/// Whether an identity is the one used unless the user picks otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IsDefault {
    Default,
    Alternate,
}

/// Whether a list groups messages into conversations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Threading {
    #[default]
    Threaded,
    Single,
}
