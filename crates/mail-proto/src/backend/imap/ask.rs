//! What an IMAP session is asked, and what it answers.

use jiff::Timestamp;
use mail_domain::{
    AccountCaps, Folder, FolderWork, Hue, Ingest, MailboxRef, MailboxRole, Membership, PartTree,
    ReadState, RemoteRef, ReplyMark, Section, Star, SyncCursor, SystemFlag,
};

/// A mailbox state the server can resynchronise from: `SELECT … (QRESYNC (uidvalidity modseq))`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resync {
    pub uidvalidity: u32,
    pub modseq: u64,
}

/// Where a survey of a mailbox starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchSince {
    Beginning,
    After { cursor: SyncCursor },
}

/// One thing a session is asked. What acts on messages acts in one mailbox: the first its
/// addresses name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Refresh [`mail_domain::AccountCaps`] from `CAPABILITY`, as observed `at`.
    FetchCaps { at: jiff::Timestamp },
    /// `LIST` the server's folders, to rebuild [`mail_domain::FolderRoles`].
    ListFolders,
    /// What a mailbox holds: every message with its flags and size, or those since a cursor.
    FetchEnvelopes {
        mailbox: MailboxRef,
        since: FetchSince,
    },
    /// Headers only, without marking the message read.
    FetchHeaders {
        /// A batch: one command asks for them all.
        remotes: Vec<RemoteRef>,
    },
    /// Whole messages, without marking them read.
    FetchBody { remotes: Vec<RemoteRef> },
    /// Flag changes since a known point, without refetching anything else.
    ///
    /// The second of the three things a sync pass must do. Gmail's IDLE reports **new mail
    /// only** — a message read or starred on another device never arrives through it — so
    /// without a timed sweep the client never learns that anything changed elsewhere. With
    /// `CONDSTORE` this is one `CHANGEDSINCE` fetch and costs almost nothing; without it, or
    /// where `HIGHESTMODSEQ` is observed not to advance, it degrades to a full flag fetch on a
    /// longer interval.
    FetchFlags {
        mailbox: MailboxRef,
        /// `None` means "everything": no modseq, or one we no longer trust.
        since_modseq: Option<u64>,
    },
    /// What was expunged from this mailbox elsewhere.
    ///
    /// The third thing a sync pass must do. Without `QRESYNC` — Gmail does not offer it — the
    /// only way is to list every UID the server holds, and RFC 7162 says outright that a
    /// CONDSTORE-only client "still has to issue a UID FETCH or a UID SEARCH"; the caller diffs
    /// that listing against `remote_map`. With `since`, and a server that has `QRESYNC`, the
    /// server names what vanished itself and there is no listing to diff.
    ListRemote {
        mailbox: MailboxRef,
        /// Where the caller's knowledge of this mailbox stands, for `QRESYNC`. `None` asks for
        /// the full listing, which is always correct and is what every server without it gets.
        since: Option<Resync>,
    },
    /// The MIME structure of each message, and none of its content: `BODYSTRUCTURE`.
    ///
    /// Asked only about messages large enough for the answer to pay for itself, and never in
    /// the envelope walk, where it would cost many times the response; here its answer decides
    /// which megabytes not to download.
    FetchStructure { remotes: Vec<RemoteRef> },
    /// Named sections of one message: `HEADER`, `2.MIME`, `2.1`.
    FetchSections {
        remote: RemoteRef,
        sections: Vec<Section>,
    },
    /// Wait in a mailbox for news of it, or until interrupted.
    Watch {
        mailbox: MailboxRef,
        /// The `UIDNEXT` this client has synced the mailbox to, when it has. A server reports
        /// its own on `SELECT`; a higher one means mail arrived after the last pass looked, and
        /// the watch returns at once rather than idling past it. `IDLE` announces only what
        /// arrives while it is running, so without this such mail waited for the next,
        /// unrelated wake-up.
        uidnext: Option<u32>,
        /// Other mailboxes to hear about on the same connection, by `NOTIFY` (RFC 5465).
        ///
        /// Empty to watch only `mailbox`. Where the server has no `NOTIFY` a watch that names
        /// any ends with `ProtoError::Unsupported` and the caller watches them another
        /// way.
        also: Vec<String>,
    },
    /// Set or clear read and star on messages. `None` leaves one as it is.
    SetFlags {
        remotes: Vec<RemoteRef>,
        read: Option<ReadState>,
        star: Option<Star>,
    },
    /// File messages under a role.
    SetMailbox {
        remotes: Vec<RemoteRef>,
        role: MailboxRole,
    },
    /// Add and take away labels, by name.
    SetLabels {
        remotes: Vec<RemoteRef>,
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// File messages into the folder at `folder`: out of the inbox and into it. On a server
    /// where mailboxes are labels that is the label added and `\Inbox` removed; elsewhere a
    /// `MOVE` into the folder.
    File {
        remotes: Vec<RemoteRef>,
        folder: String,
    },
    /// Add a keyword to messages or take it off: `UID STORE ±FLAGS (…)`. A server that cannot
    /// keep keywords treats it as done.
    Keyword {
        remotes: Vec<RemoteRef>,
        keyword: mail_domain::receipt::Keyword,
        /// Put on, or taken off.
        membership: mail_domain::Membership,
    },
    /// Upload a message into a mailbox: imported mail, or the copy of a sent message.
    Append {
        mailbox: MailboxRef,
        flags: Vec<SystemFlag>,
        /// The internal date to give it. `None` leaves it to the server: now.
        date: Option<Timestamp>,
        raw: Vec<u8>,
    },
    /// Expunge in general. Refused: see [`mail_domain::ExpungeMeans`].
    Expunge { remotes: Vec<RemoteRef> },
    /// Delete these messages for good, from the Trash or Spam folder they are in: `UID STORE
    /// +FLAGS.SILENT (\Deleted)` and `UID EXPUNGE` of exactly those UIDs (RFC 4315), and never a
    /// bare `EXPUNGE`, which would take other clients' `\Deleted` mail with it.
    ///
    /// Refused for an address in any other folder, whatever [`mail_domain::ExpungeMeans`] says.
    Destroy { remotes: Vec<RemoteRef> },
    /// Create, rename, delete or follow a mailbox.
    Folder(FolderWork),
    /// Put `raw`, a copy of a draft, in the Drafts mailbox at `mailbox`, and say where it
    /// landed. The copies already there stay: see [`Ask::RemoveDraft`].
    KeepDraft {
        mailbox: MailboxRef,
        /// The draft's `Message-ID`, without angle brackets.
        message_id: String,
        raw: Vec<u8>,
    },
    /// What the Drafts mailbox at `mailbox` holds: the address of every message marked a draft
    /// and not deleted.
    ListDrafts { mailbox: MailboxRef },
    /// The `Message-ID` header of each of `remotes`, drafts a listing found in one mailbox
    /// under one `UIDVALIDITY`.
    DescribeDrafts { remotes: Vec<RemoteRef> },
    /// Remove the one copy of a draft at `remote`, in the Drafts mailbox.
    RemoveDraft { remote: RemoteRef },
    /// Where mailboxes are labels (Gmail), move the copy of a draft at `remote` out of Drafts
    /// into the Trash at `trash` with `UID MOVE`, to be destroyed there. Nothing is sent without
    /// `UIDPLUS` and `MOVE`. Answered by [`Told::Moved`].
    TrashDraft { remote: RemoteRef, trash: String },
    /// Remove every copy of a draft from the Drafts mailbox at `mailbox`.
    DropDraft {
        mailbox: MailboxRef,
        /// The draft's `Message-ID`, without angle brackets.
        message_id: String,
    },
    /// Copy messages into the folder at `folder`, leaving them where they are: `UID COPY`, or the
    /// label added where mailboxes are labels (Gmail).
    Copy {
        remotes: Vec<RemoteRef>,
        folder: String,
    },
    /// Flag messages in a colour: `\Flagged` with Apple Mail's colour keywords set and the others
    /// cleared ([`Hue::flag_keywords`]).
    SetFlag { remotes: Vec<RemoteRef>, hue: Hue },
}

/// What came of an [`Ask`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    Ingested(Box<Ingest>),
    Caps(Box<AccountCaps>),
    /// What [`Ask::ListFolders`] found: the roles folded into the capabilities,
    /// and every mailbox the server lists, with whether the user follows it.
    ///
    /// Its own variant rather than more fields on `Caps`, because only a listing has folders
    /// to report, and a `Caps` carrying an empty list would be indistinguishable from a server
    /// with no mailboxes.
    Folders {
        caps: Box<AccountCaps>,
        listed: Vec<Folder>,
    },
    /// Flags, labels or mailbox membership are now confirmed on the server.
    Applied,
    /// Messages were moved into another mailbox, and each address they had names nothing now.
    ///
    /// Its own variant rather than [`Told::Applied`], because the caller must act on it:
    /// an operation queued behind the move and sent to the old address is answered OK and does
    /// nothing, since a UID set naming no message is not an error (RFC 9051 §6.4.8).
    Moved {
        moved: Vec<Moved>,
        /// The mailbox they were moved into.
        into: String,
    },
    /// Messages were copied into another mailbox, and stay where they were: each address they
    /// had still names them, and each copy's, where the server said it, names them too.
    ///
    /// Its own variant for the same reason as [`Told::Moved`]: the caller keeps the new
    /// addresses, so the sync of the destination finds the copies held.
    Copied(Vec<Moved>),
    /// A message was uploaded. `remote` is where it landed, when the server said
    /// (`APPENDUID`, RFC 4315); `None` when it did not, and then only a later sync finds it.
    Appended {
        remote: Option<RemoteRef>,
    },
    /// The whole of what a Drafts mailbox holds, for [`Ask::ListDrafts`], under the mailbox's
    /// `uidvalidity`. A listing that did not come whole is a failure, never a shorter list.
    Drafts {
        uidvalidity: u32,
        listed: Vec<RemoteRef>,
    },
    /// Each message [`Ask::DescribeDrafts`] named, with the bytes of its `Message-ID` header.
    /// One the server did not describe is a failure.
    DraftHeaders(Vec<(RemoteRef, Vec<u8>)>),
    /// One message's raw bytes, as the server gave them.
    ///
    /// Not folded into [`Told::Ingested`] because an `Ingest` carries fully-built
    /// `Message` values, and a protocol machine cannot build one: a `Message` needs a
    /// `MessageId`, a `ThreadId` and a stored `BlobHash`, none of which the wire supplies. The
    /// runtime stores the bytes, assigns the ids, and parses.
    Fetched {
        /// One entry per message the batch retrieved, in arrival order.
        items: Vec<(RemoteRef, Vec<u8>)>,
        /// What the server said about each message's state, where it said anything.
        ///
        /// The header fetch asks for `FLAGS` alongside the headers. A sweep would not say them
        /// later: `CHANGEDSINCE` never revisits old mail.
        flags: Vec<(RemoteRef, ReadState, Star)>,
        /// Each message's flag colour, from the same `FLAGS`, where the server keeps keywords;
        /// [`mail_domain::Ingest::flag_colors`] says how it is applied.
        flag_colors: Vec<(RemoteRef, Hue)>,
        /// Each message's reply marks, from the same `FLAGS`;
        /// [`mail_domain::Ingest::reply_marks`] says how they are applied.
        reply_marks: Vec<(RemoteRef, ReplyMark, Membership)>,
        /// Each message's labels read from its keywords, where labels are keywords
        /// ([`mail_domain::ServerLabels::Keywords`]); empty everywhere else. Complete, as
        /// [`mail_domain::Ingest::label_names`] is.
        label_names: Vec<(RemoteRef, Vec<String>)>,
    },
    /// A watch saw activity. The caller schedules a fetch.
    Woken,
    /// A `QRESYNC` select: what changed, and what the server says was expunged.
    ///
    /// Not [`Told::Ingested`], because the caller must treat it differently and getting
    /// that wrong is catastrophic. After a full listing the caller diffs what it holds against
    /// what the server listed; this lists nothing, so the same diff would conclude that every
    /// message in the mailbox had been deleted.
    ///
    /// `vanished` is UID ranges exactly as the server sent them, not expanded: a server may
    /// report `1:4294967295`, and only the caller knows which of those UIDs it ever held.
    /// `ingest.gone` is empty; the caller fills it.
    Resynced {
        ingest: Box<Ingest>,
        vanished: Vec<(u32, u32)>,
    },
    /// Each message's MIME tree, for [`Ask::FetchStructure`]. A message the server
    /// described in a way that cannot be rebuilt — a multipart with no boundary — is left out,
    /// and the caller fetches it whole.
    Structures(Vec<(RemoteRef, PartTree)>),
    /// The sections asked for, by name, as the server sent them: still transfer-encoded.
    Sections {
        remote: RemoteRef,
        parts: Vec<(String, Vec<u8>)>,
    },
}

/// One message moved or copied into another mailbox: the address it had, and the one it has
/// there now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub from: RemoteRef,
    /// Where the server said it put the message (`COPYUID`, RFC 4315), or `None` where it did
    /// not say. Then only a later sync of the destination finds it, and `from` is still not
    /// where it is.
    pub to: Option<RemoteRef>,
}
