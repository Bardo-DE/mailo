//! How local objects relate to what is on a server, and what we ask a server to do.
//!
//! These types live in the domain rather than in a protocol crate because `mail-store`
//! persists them — `remote_map`, `sync_state` and `outbox` — and `mail-store` does not depend
//! on `mail-proto`. They are protocol-neutral vocabulary; wire *syntax* stays in `mail-proto`.

use crate::blob_hash::BlobHash;
use crate::id::AccountId;
use crate::id::DraftId;
use crate::jmap_id::JmapEmailId;
use crate::receipt::DeliveryReport;
use crate::section::Section;
use crate::state::MailboxRole;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// An IMAP system flag a message can be uploaded with (RFC 3501 §2.3.2).
///
/// A closed set, and deliberately without `\Deleted`: an upload that arrives already marked for
/// expunging is a message the next `EXPUNGE` anywhere destroys, and this client never expunges.
/// `\Recent` is the server's to set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemFlag {
    Seen,
    Answered,
    Flagged,
    Draft,
}

/// One server-side mailbox. `"INBOX"` for POP3, which has only one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MailboxRef {
    pub account: AccountId,
    /// The IMAP folder path exactly as the server spells it, e.g. `"[Gmail]/All Mail"`.
    pub path: String,
}

/// Where a message sits on a server.
///
/// **This is many-to-one with [`crate::MessageId`], not a bijection.** On Gmail the same
/// message exists in `INBOX` and `[Gmail]/All Mail` under *different* UIDs, and again in
/// `[Gmail]/Sent` if you sent it. Identity comes from [`crate::MessageKey`]; a `RemoteRef` is
/// only an address. Treating it as an identity duplicates every message on the first sync.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum RemoteRef {
    Imap {
        mailbox: String,
        /// Scopes `uid`. When the server reports a different value, every `uid` for this
        /// mailbox is meaningless and the mapping must be rebuilt.
        uidvalidity: u32,
        uid: u32,
    },
    Pop {
        uidl: String,
    },
    /// A message in a Microsoft Graph mail folder.
    ///
    /// Graph's id is not an identity either, and less of one than a UID: it changes when the
    /// message moves to another folder. Identity is the `internetMessageId`, through
    /// [`crate::MessageKey`], as everywhere; a move this client makes is remapped to the id the
    /// move returned, and one made elsewhere arrives as a removal from one folder and a new
    /// message in another, which the key joins back into one.
    Graph {
        /// The folder's path as this client names it ([`MailboxRef::path`]), not Graph's id.
        mailbox: String,
        id: String,
    },
    /// A JMAP email (RFC 8621 §4), by the id the server gave it.
    ///
    /// No mailbox, unlike IMAP: a JMAP id names the email wherever it is filed, and an email in
    /// three mailboxes is one email with one id. Its mailboxes are membership, the way Gmail's
    /// labels are, and are synced as a role and labels rather than as addresses. Every JMAP
    /// address is therefore held under the one mailbox [`JMAP_ALL`].
    Jmap {
        email_id: JmapEmailId,
    },
}

/// The mailbox every JMAP address is held under: all of the account's mail at once.
///
/// JMAP syncs an account, not a mailbox — `Email/changes` reports every email that changed
/// anywhere — so there is one cursor and one set of addresses per account, and this names it.
/// `*` because no IMAP server lists it and POP3 uses `INBOX`, so an address row under it can
/// only be a JMAP one.
pub const JMAP_ALL: &str = "*";

/// How far a mailbox has been synced. Per mailbox, not per account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum SyncCursor {
    Imap {
        uidvalidity: u32,
        uidnext: u32,
        /// `HIGHESTMODSEQ`, when the server offers `CONDSTORE`. Enables incremental flag
        /// sync instead of refetching every flag on every poll.
        modseq: Option<u64>,
    },
    /// POP3 keeps no cursor: every poll lists `UIDL` in full and diffs against `remote_map`.
    Pop,
    /// Where a Graph delta query over one folder got to: the `@odata.deltaLink` that ends a
    /// round, or the `@odata.nextLink` of a round a pass stopped partway through. Either is
    /// followed as it is; Graph encodes everything the first request asked for into it.
    Graph { delta_link: String },
    /// JMAP's state strings (RFC 8620 §5.2): what `Email/changes` and `Mailbox/changes` are asked
    /// to report changes since. Opaque; only the server can compare two of them.
    Jmap {
        email_state: String,
        mailbox_state: String,
    },
}

/// Whether the server's `UIDVALIDITY` still matches what we stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UidValidity {
    Same,
    /// Every `remote_map` row for this mailbox must be dropped and the mailbox refetched.
    Reset,
}

impl UidValidity {
    /// Whether the mailbox the server just described is the one we hold rows for.
    ///
    /// `UIDVALIDITY` is IMAP's answer to "are these UIDs still the same UIDs". A server that
    /// recreates a mailbox — restored from backup, migrated, or a folder deleted and remade with
    /// the same name — must change it, and every UID we stored then addresses a different
    /// message or none at all. Continuing to use them is not a stale cache; it is marking the
    /// wrong mail read and fetching bodies onto the wrong headers.
    ///
    /// Deliberately conservative in three places, because [`UidValidity::Reset`] throws away
    /// every `remote_map` row for the mailbox and makes the next sync refetch it whole:
    ///
    /// - No stored cursor is a first sync. There is nothing to invalidate.
    /// - A zero on either side means the server did not say, and "did not say" is not "changed".
    /// - A POP cursor on either side has no `UIDVALIDITY` to compare; POP3 identity is the UIDL
    ///   and is handled by its own diff.
    pub fn between(stored: Option<&SyncCursor>, fresh: &SyncCursor) -> UidValidity {
        let (
            Some(SyncCursor::Imap {
                uidvalidity: was, ..
            }),
            SyncCursor::Imap {
                uidvalidity: now, ..
            },
        ) = (stored, fresh)
        else {
            return UidValidity::Same;
        };
        if *was != 0 && *now != 0 && was != now {
            UidValidity::Reset
        } else {
            UidValidity::Same
        }
    }
}

/// A mailbox state the server can resynchronise from: `SELECT … (QRESYNC (uidvalidity modseq))`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resync {
    pub uidvalidity: u32,
    pub modseq: u64,
}

/// Where to resume a fetch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum FetchSince {
    Beginning,
    After { cursor: SyncCursor },
}

/// A unit of remote work. Queued in the outbox, retried with backoff, drained serially per
/// account so that two operations on one thread have a defined result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum ProtoOp {
    /// Refresh [`crate::AccountCaps`] from `CAPABILITY` / `CAPA`.
    FetchCaps,
    /// `LIST` the server's folders, to rebuild [`crate::FolderRoles`].
    ListFolders,
    FetchEnvelopes {
        mailbox: MailboxRef,
        since: FetchSince,
    },
    /// Headers only, without marking the message read.
    ///
    /// POP3 `TOP n 0` and IMAP envelope fetches both do this, for the same reason: retrieving
    /// whole messages to populate a list view is slow, and on POP3 it is also destructive —
    /// `RETR` sets the seen flag on Dovecot and `TOP` does not, so a first sync over a large
    /// maildrop would mark the user's entire mailbox read in their webmail.
    FetchHeaders {
        /// A batch, not one message.
        ///
        /// A connection is authenticated once and then used for many commands. Asking for one
        /// message per operation means either a new connection each time — 2372 of them on the
        /// maildrop we measured, which a server will rate-limit — or a session waiting forever
        /// for a greeting the connection already consumed. An end-to-end test found the second.
        remotes: Vec<RemoteRef>,
    },
    FetchBody {
        remotes: Vec<RemoteRef>,
    },
    SetFlags {
        remotes: Vec<RemoteRef>,
        read: Option<crate::state::ReadState>,
        star: Option<crate::state::Star>,
    },
    SetMailbox {
        remotes: Vec<RemoteRef>,
        role: MailboxRole,
    },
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
    /// Add a keyword to messages: `UID STORE +FLAGS (…)` on IMAP. A server that cannot keep
    /// keywords, and POP3, which has no flags at all, treat it as done.
    AddKeyword {
        remotes: Vec<RemoteRef>,
        keyword: crate::receipt::Keyword,
    },
    /// Upload a message into a mailbox: imported mail, or the copy of a sent message. A draft's
    /// copy in Drafts is [`ProtoOp::KeepDraft`], which also replaces the copy before it.
    ///
    /// `flags` and `date` are the message's own, said explicitly rather than derived from the
    /// destination: a draft is `\Draft \Seen` because it is a draft, and an imported message
    /// read ten years ago is `\Seen` wherever it goes. It carried a `MailboxRole` until import
    /// needed flags that no role implies; an outbox row of that shape still reads, flagless.
    Append {
        mailbox: MailboxRef,
        #[serde(default)]
        flags: Vec<SystemFlag>,
        /// The internal date to give it, so an old message sorts where it belongs rather than
        /// as the newest thing in the folder. `None` leaves it to the server: now.
        #[serde(default)]
        date: Option<Timestamp>,
        raw: BlobHash,
    },
    /// Hand one composed message to the submission server.
    ///
    /// Everything here is frozen at the moment the user pressed send, which is why the bytes
    /// are a [`BlobHash`] rather than a draft to re-render: a draft edited while the outbox was
    /// backed off would otherwise send the edit, not what was sent.
    Submit {
        draft: DraftId,
        /// The exact bytes to transmit.
        raw: BlobHash,
        /// `MAIL FROM` — the return path for bounces.
        mail_from: String,
        /// `RCPT TO`: `To`, `Cc` **and** `Bcc`.
        ///
        /// Carried here rather than re-derived from `raw`, and that is the whole point. The
        /// transmitted headers deliberately omit `Bcc`, so a recipient list
        /// parsed back out of the bytes would silently drop every blind recipient — on the
        /// retry, not on the first attempt, which is the worst way to find out.
        rcpt_to: Vec<String>,
        /// Whether `RCPT TO` asks for delivery reports (RFC 3461 `NOTIFY`). Frozen with the rest,
        /// and defaulted so an outbox row written before reports existed still loads, asking for
        /// none.
        #[serde(default)]
        delivery: DeliveryReport,
    },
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
        #[serde(default)]
        since: Option<Resync>,
    },
    /// Expunge in general. Refused by every backend: see [`crate::ExpungeMeans`]. What deletes
    /// mail is [`ProtoOp::Destroy`], which is narrower.
    Expunge {
        remotes: Vec<RemoteRef>,
    },
    /// Delete these messages for good, from the Trash or Spam folder they are in.
    ///
    /// Queued only by the user's own "Delete forever" or "Empty Trash" ([`crate::Op::Destroy`]).
    /// A backend refuses an address in any folder but the account's Trash or Spam, whatever
    /// [`crate::ExpungeMeans`] says, so this never destroys mail anywhere else. On IMAP that is
    /// `UID STORE +FLAGS.SILENT (\Deleted)` and `UID EXPUNGE` of exactly those UIDs (RFC 4315),
    /// and never a bare `EXPUNGE`, which would take other clients' `\Deleted` mail with it; on
    /// JMAP `Email/set` `destroy`; on Graph `DELETE` of the message.
    Destroy {
        remotes: Vec<RemoteRef>,
    },
    /// The MIME structure of each message, and none of its content: IMAP `BODYSTRUCTURE`.
    ///
    /// Asked only about messages large enough for the answer to pay for itself, and never in
    /// the envelope walk, where it would cost many times the response; here its answer decides
    /// which megabytes not to download.
    FetchStructure {
        remotes: Vec<RemoteRef>,
    },
    /// Named sections of one message: `HEADER`, `2.MIME`, `2.1`. IMAP only.
    FetchSections {
        remote: RemoteRef,
        sections: Vec<Section>,
    },
    Watch {
        mailbox: MailboxRef,
        /// The `UIDNEXT` this client has synced the mailbox to, when it has. A server reports
        /// its own on `SELECT`; a higher one means mail arrived after the last pass looked, and
        /// the watch returns at once rather than idling past it. `IDLE` announces only what
        /// arrives while it is running, so without this such mail waited for the next,
        /// unrelated wake-up.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uidnext: Option<u32>,
        /// Other mailboxes to hear about on the same connection, IMAP `NOTIFY` (RFC 5465).
        ///
        /// Empty to watch only `mailbox`. Where the server has no `NOTIFY` a watch that names
        /// any ends with `ProtoError::Unsupported` and the caller watches them another
        /// way.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<String>,
    },
    /// Create, rename, delete or follow a mailbox. IMAP only.
    Folder(crate::folder::FolderWork),
    /// Put the draft's latest bytes in the Drafts mailbox at `mailbox`, and remove the copies of
    /// it already there. The bytes are made from the draft when this runs, and staged as an
    /// [`ProtoOp::Append`]'s are; nothing is stored for them.
    ///
    /// The copies are found by `message_id`, which is the draft's own and the same in every
    /// copy, rather than by where an earlier upload said it landed: a server need not say
    /// (`APPENDUID` is optional, and some that list `UIDPLUS` never send it), and an upload cut
    /// off before its answer leaves a copy nobody was told of. Found first, then the upload,
    /// then those found removed, so a failure part way leaves a copy too many and never none;
    /// the next upload finds the extra one and removes it with the rest.
    ///
    /// On IMAP the removal is `UID STORE +FLAGS.SILENT (\Deleted)` and `UID EXPUNGE` of exactly
    /// the UIDs found, in a folder the server lists as Drafts; without `UIDPLUS` the old copies
    /// are left marked `\Deleted`, and never taken with a bare `EXPUNGE`. On JMAP `Email/query`,
    /// `Email/import` and `Email/set` `destroy`. Nothing is kept here: the copy is the server's.
    KeepDraft {
        draft: DraftId,
        mailbox: MailboxRef,
        /// The draft's `Message-ID`, without angle brackets.
        message_id: String,
    },
    /// Remove every copy of a draft from the Drafts mailbox at `mailbox`: it was sent, or
    /// discarded. Found and removed as [`ProtoOp::KeepDraft`] removes the copies it replaces.
    DropDraft {
        draft: DraftId,
        mailbox: MailboxRef,
        /// The draft's `Message-ID`, without angle brackets.
        message_id: String,
    },
    /// Copy messages into the folder at `folder`, leaving them where they are: `UID COPY` on
    /// IMAP, the label added where mailboxes are labels (Gmail, JMAP), and `POST …/copy` on
    /// Microsoft Graph.
    ///
    /// Each message is named by one address. Copying every address a message has would put as
    /// many copies in the folder as the message has places.
    Copy {
        remotes: Vec<RemoteRef>,
        folder: String,
    },
    /// Flag messages in a colour. On IMAP `\Flagged` with Apple Mail's colour keywords set and
    /// the others cleared ([`crate::Hue::flag_keywords`]); on JMAP the same keywords; on Graph,
    /// which has no colours, the flag alone.
    SetFlag {
        remotes: Vec<RemoteRef>,
        hue: crate::hue::Hue,
    },
}

#[cfg(test)]
mod uidvalidity_tests {
    use super::*;

    fn imap(uidvalidity: u32) -> SyncCursor {
        SyncCursor::Imap {
            uidvalidity,
            uidnext: 10,
            modseq: None,
        }
    }

    /// `(name, the cursor before, the cursor after, what changed)`.
    #[test]
    fn uidvalidity_between_cases() {
        let cases: Vec<(&str, Option<SyncCursor>, SyncCursor, UidValidity)> = vec![
            // The whole point: every stored UID now addresses a different message, or none.
            (
                "a changed uidvalidity invalidates the mailbox",
                Some(imap(42)),
                imap(43),
                UidValidity::Reset,
            ),
            (
                "an unchanged uidvalidity keeps everything",
                Some(imap(42)),
                imap(42),
                UidValidity::Same,
            ),
            (
                "a first sync has nothing to invalidate",
                None,
                imap(42),
                UidValidity::Same,
            ),
            // Silence is not a change. Zero is what this code records when the server said
            // nothing. Treating that as a reset would refetch the entire mailbox every time a
            // server omitted the response code.
            (
                "silence before is not a change",
                Some(imap(0)),
                imap(42),
                UidValidity::Same,
            ),
            (
                "silence after is not a change",
                Some(imap(42)),
                imap(0),
                UidValidity::Same,
            ),
            (
                "pop before has no uidvalidity to compare",
                Some(SyncCursor::Pop),
                imap(42),
                UidValidity::Same,
            ),
            (
                "pop after has no uidvalidity to compare",
                Some(imap(42)),
                SyncCursor::Pop,
                UidValidity::Same,
            ),
        ];
        for (name, before, after, want) in &cases {
            assert_eq!(
                UidValidity::between(before.as_ref(), after),
                *want,
                "{name}"
            );
        }
    }
}
