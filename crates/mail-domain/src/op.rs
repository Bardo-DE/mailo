//! What the user does, and the local mutations it produces.
//!
//! # Why `Applied::remote` is always `None` today
//!
//! [`Op::apply`] is handed a thread and its messages. Every addressable field of a
//! [`ProtoOp`] that a user op could produce -- `SetFlags`, `SetMailbox`, `SetLabels`,
//! `Expunge` -- is addressed by [`crate::RemoteRef`], and a `RemoteRef` is not reachable from
//! a [`Message`]: the `(account, mailbox, uidvalidity, uid)` mapping is the `remote_map`
//! table in `mail-store`, and it is many-to-one, so it cannot be recomputed here even in
//! principle. `ProtoOp::SetLabels` needs the same thing twice over: its `add`/`remove` are
//! server-side label *names*, while [`Op::Label`] carries a [`LabelId`] and this crate has no
//! label table to resolve it against.
//!
//! So `apply` cannot build a complete `ProtoOp`, and it does not build an incomplete one.
//! `Some(ProtoOp::SetFlags { remotes: vec![], .. })` would enqueue an operation that touches
//! zero messages -- precisely the "queued no-op" the capability branches exist to avoid --
//! and it would be indistinguishable in the outbox from a genuinely local-only account.
//! Until the interface grows a way to express "this op, against these `MessageId`s, for the
//! store to resolve", the honest value is `None` and the remote work is the caller's to
//! build. `caps` is unused for exactly the same reason: no capability changes the *local*
//! mutation, only the remote one. This is reported as a frozen-interface finding rather than
//! worked around here.

use crate::account::{AccountCaps, ArchiveMeans, ServerLabels};
use crate::blob_hash::BlobHash;
use crate::content::Label;
use crate::draft::Draft;
use crate::folder::{Folder, FolderWork};
use crate::hue::Hue;
use crate::id::{ChangeId, DraftId, LabelId, MessageId, ThreadId};
use crate::message::ThreadSummary;
use crate::message::{Message, Thread};
use crate::receipt::{DeliveryReport, Keyword};
use crate::remote::MailboxRef;
use crate::state::{
    FollowUp, MailboxRole, MailboxSet, Membership, Mute, Pin, ReadState, ReplyMark, Report, Snooze,
    Star, added, is_added,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// What an operation acts on. Plural: "mark 40 as read" is one action with one undo entry
/// and one queued [`ProtoOp`], not forty of each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Target {
    Threads(Vec<ThreadId>),
    Messages(Vec<MessageId>),
}

/// What a press is on: a conversation, or one message of it alone, as a list that shows a message
/// to a row has it.
///
/// Built where the press is heard, from the row or the reader, and handed on unchanged, so that
/// nothing after it has to ask what is open to know what was meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum On {
    Conversation(ThreadId),
    Message(ThreadId, MessageId),
}

impl On {
    /// `message` of `thread` alone, or `thread` whole when none is named.
    pub fn of(thread: ThreadId, message: Option<MessageId>) -> Self {
        message.map_or(Self::Conversation(thread), |message| {
            Self::Message(thread, message)
        })
    }

    /// The conversation, or the one the message is in.
    pub fn thread(self) -> ThreadId {
        match self {
            Self::Conversation(thread) | Self::Message(thread, _) => thread,
        }
    }

    /// The one message, when it is not the whole conversation.
    pub fn message(self) -> Option<MessageId> {
        match self {
            Self::Conversation(_) => None,
            Self::Message(_, message) => Some(message),
        }
    }

    /// Whether `other` is this or a part of it.
    pub fn holds(self, other: Self) -> bool {
        self == other || self == Self::Conversation(other.thread())
    }

    pub fn target(self) -> Target {
        match self {
            Self::Conversation(thread) => Target::Threads(vec![thread]),
            Self::Message(_, message) => Target::Messages(vec![message]),
        }
    }
}

/// An operation the user can perform.
///
/// Reply, forward and send are deliberately absent. They create a [`Draft`], which has its own
/// lifecycle ([`crate::SendState`]) — folding them in here forced `Op::Reply(Compose)` into
/// saved views, where no draft exists yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Op {
    /// Out of the inbox. What the conversation holds elsewhere stays there, and a reminder that
    /// had come back ([`FollowUp::Returned`]) is answered by it.
    Archive,
    Trash,
    /// Out of Trash, Archive or Spam, back to Inbox.
    Restore,
    /// [`Op::Restore`] for what the conversation has in this one of the three: pressed where the
    /// Archive is listed, it leaves in Trash what was deleted. [`Op::Restore`] itself once the
    /// conversation has nothing there.
    RestoreFrom(MailboxRole),
    /// [`Op::File`] for what the conversation has in this one place: pressed where Trash is
    /// listed, it files what was deleted. [`Op::File`] itself once the conversation has nothing
    /// there.
    FileFrom(MailboxRole, LabelId),
    Spam,
    SetRead(ReadState),
    SetStar(Star),
    Label(LabelId, Membership),
    SetSnooze(Snooze),
    SetPin(Pin),
    /// Keep a conversation's new mail out of the inbox, or stop. Local like snooze and pin: the
    /// conversation's state changes here and nothing is sent. What a mute does to mail arriving
    /// later is the store's to carry out at arrival, as ordinary operations on those messages.
    SetMute(Mute),
    /// Ask to be reminded if nobody answers a conversation, move a reminder on, or let it go.
    /// Local like snooze: the conversation's state changes here and nothing is sent. Whether a
    /// reply arrived is decided when the reminder comes due, by the caller that can see the
    /// user's addresses, and applied as another `SetFollowUp`.
    SetFollowUp(FollowUp),
    /// Out of the inbox into the folder this label names: a label and an archive in one, which
    /// is what moving to a folder is where mailboxes are labels, and what a `MOVE` into that
    /// folder leaves behind locally everywhere else.
    ///
    /// One op rather than the two, because on a server with folders they are one command: a
    /// label and an archive queued apart would move the message into Archive and then find
    /// nothing left in the inbox to file.
    File(LabelId),
    /// Delete for good: out of this client and off the server, with no way back.
    ///
    /// Only for mail already in Trash or Spam, which is where a user has said a message is
    /// finished with; anywhere else deleting stays a move to Trash ([`Op::Trash`]). [`Op::apply`]
    /// leaves every other message untouched, so no gesture can destroy mail in the inbox or an
    /// archive. It has no undo: the server's copy is gone once it is sent, and its inverse is
    /// empty.
    Destroy,
    /// Into the folder this label names as well, leaving it where it is: the label added and
    /// nothing else, which is a copy where mailboxes are labels, and what a `COPY` into that
    /// folder leaves behind locally everywhere else.
    ///
    /// A copy of a message is not a second message here. The server's copy has the same
    /// identity ([`crate::MessageKey`]) as the original, so the sync that finds it maps its
    /// address to the message this client already holds, as a message in two IMAP folders is
    /// one message with two addresses.
    Copy(LabelId),
    /// Flag in a colour: starred, as [`Op::SetStar`] stars, with the flag drawn in `Hue`.
    /// Clearing a flag is `SetStar(Star::Unstarred)`, which also puts the colour back to red.
    Flag(Hue),
}

/// An operation with its payload stripped: "which action", without "that action's arguments".
///
/// What a hover strip, a keybinding or an undo label needs. Includes the draft-creating
/// actions, which are affordances rather than [`Op`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    Archive,
    Trash,
    Restore,
    Spam,
    MarkRead,
    MarkUnread,
    Star,
    Unstar,
    AddLabel,
    RemoveLabel,
    Snooze,
    Pin,
    Mute,
    /// Remind me if no reply. See [`Op::SetFollowUp`].
    FollowUp,
    /// Delete forever, from Trash or Spam. See [`Op::Destroy`].
    Destroy,
    Reply,
    ReplyAll,
    Forward,
}

/// An operation bound to its targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub target: Target,
    pub op: Op,
}

/// One local mutation. Domain-level: a `Change` never mentions a table or a column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Change {
    MessageRead(MessageId, ReadState),
    MessageStar(MessageId, Star),
    MessageMailbox(MessageId, MailboxRole),
    MessageLabel(MessageId, LabelId, Membership),
    ThreadSnooze(ThreadId, Snooze),
    ThreadPin(ThreadId, Pin),
    ThreadMute(ThreadId, Mute),
    ThreadFollowUp(ThreadId, FollowUp),
    MessageUpsert(Box<Message>),
    MessageDelete(MessageId),
    LabelUpsert(Label),
    DraftUpsert(Box<Draft>),
    DraftDelete(DraftId),
    /// A label and every message's membership of it. Membership is removed first by the
    /// caller, with [`Change::MessageLabel`], so that thread summaries are rebuilt from it.
    LabelRemove(LabelId),
    /// A mailbox as listed, added or replaced.
    FolderUpsert(Folder),
    /// A mailbox gone. Only the folder: its messages' server addresses are dropped when the
    /// server confirms the delete, because an undo cannot put them back.
    FolderRemove(MailboxRef),
    /// A mailbox and everything beneath it renamed, with every record keyed by those names:
    /// server addresses, sync cursors and, where mailboxes are labels, the labels.
    ///
    /// `delimiter` is the renamed folder's, which is what "beneath" is measured with.
    FolderRename {
        from: MailboxRef,
        to: String,
        delimiter: Option<char>,
    },
    /// A message's flag colour. Means something only while the message is starred.
    MessageFlag(MessageId, Hue),
    /// A reply mark put on a message, or taken off it.
    MessageMark(MessageId, ReplyMark, Membership),
    /// Whether a message is reported as phishing, which keeps its links and remote pictures
    /// off.
    MessageReport(MessageId, Report),
}

/// A set of mutations applied as one unit.
///
/// Distinct from [`crate::Ingest`] on purpose. A patch is small, invertible and optimistic; an
/// ingest is bulk, not invertible, and *is* the truth. One type for both produces a mega-enum
/// whose `apply` is a 300-line match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    pub id: ChangeId,
    pub changes: Vec<Change>,
}

/// Remote work implied by an [`Op`], addressed in **local** ids.
///
/// Not a [`ProtoOp`]. `Op::apply` cannot build one: every `ProtoOp` a user op could produce is
/// addressed by [`crate::RemoteRef`], and the local-id-to-`RemoteRef` mapping is `remote_map`
/// in `mail-store`, which is **many-to-one**, so it cannot be
/// recomputed here even in principle. `SetLabels` has a second, independent blocker: it needs
/// server-side label *names*, and this crate has no label table to resolve a [`LabelId`]
/// against.
///
/// So the domain states the *intent* and `Store::enqueue` resolves it into a `ProtoOp`, being
/// the only place where `remote_map` and `labels` both exist. `ProtoOp` itself is unchanged,
/// which matters: it is a persisted outbox schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum RemoteIntent {
    SetFlags {
        messages: Vec<MessageId>,
        read: Option<ReadState>,
        star: Option<Star>,
    },
    SetMailbox {
        messages: Vec<MessageId>,
        role: MailboxRole,
    },
    SetLabels {
        messages: Vec<MessageId>,
        add: Vec<LabelId>,
        remove: Vec<LabelId>,
    },
    /// Put a keyword on messages, for other clients to read, or take it off.
    ///
    /// [`Keyword::Phishing`] is taken off when a report is withdrawn. The others are only ever
    /// added: each records that something happened, and nothing un-happens it. A reply mark's
    /// ([`Keyword::mark`]) is also on the message here and re-layered until the server has it;
    /// what the rest record is kept by the store beside the message.
    #[serde(rename = "add_keyword")]
    SetKeyword {
        messages: Vec<MessageId>,
        keyword: Keyword,
        #[serde(default = "added", skip_serializing_if = "is_added")]
        membership: Membership,
    },
    /// Submit a composed message.
    ///
    /// The odd one out, and deliberately in the same queue as the rest. A send needs exactly
    /// what a flag change needs — ordering against the user's other actions, backoff on a
    /// transient refusal, and a record that survives a restart — and a second queue beside the
    /// outbox would be a second implementation of all three.
    ///
    /// It carries no `messages`: a submission does not address an existing message, it *is*
    /// the new one. Everything it needs was resolved when the user pressed send.
    Send {
        draft: DraftId,
        raw: BlobHash,
        mail_from: String,
        rcpt_to: Vec<String>,
        /// Whether the envelope asks for delivery reports, as the draft did when it was sent.
        #[serde(default)]
        delivery: DeliveryReport,
    },
    /// Create, rename, delete or follow a mailbox.
    ///
    /// Addresses no message, like [`RemoteIntent::Send`], so it resolves to the identical
    /// [`crate::ProtoOp::Folder`] without consulting `remote_map`.
    Folder(FolderWork),
    /// File messages into the folder a label names: out of the inbox, into that folder.
    ///
    /// Resolved by the store to [`crate::ProtoOp::File`] with the label's name, which is the
    /// folder's path.
    File {
        messages: Vec<MessageId>,
        label: LabelId,
    },
    /// Delete messages for good, where they are in Trash or Spam. Resolved by the store to
    /// [`crate::ProtoOp::Destroy`], with the addresses they are held at when it is queued: the
    /// local copies are removed at once, and with them what `remote_map` knew.
    Destroy { messages: Vec<MessageId> },
    /// Upload a message into a mailbox, e.g. imported mail.
    ///
    /// Addresses no existing message either: the bytes are the new one. Resolves to the
    /// identical [`crate::ProtoOp::Append`].
    Append {
        mailbox: MailboxRef,
        flags: Vec<crate::remote::SystemFlag>,
        date: Option<Timestamp>,
        raw: BlobHash,
    },
    /// Keep a copy of a draft in the server's Drafts mailbox, in place of any copy put there
    /// before, so the draft can be finished on another device.
    ///
    /// Addresses no message this client holds: the copy is never brought in as one, and the
    /// copies it replaces are found on the server by `message_id`, which a draft keeps however
    /// often it is rebuilt. Carries no bytes: the copy is made from the draft as it stands when
    /// the upload runs, so nothing is stored for it and a queued one is never stale. Resolves to
    /// the identical [`crate::ProtoOp::KeepDraft`]; a second upload of the same draft queued
    /// while one waits takes its place in the outbox.
    KeepDraft {
        draft: DraftId,
        mailbox: MailboxRef,
        /// The draft's `Message-ID`, without angle brackets.
        message_id: String,
    },
    /// Remove a draft's copies from the server's Drafts mailbox, once it is sent or discarded.
    /// Resolves to the identical [`crate::ProtoOp::DropDraft`], and takes the place of any upload
    /// of the draft still waiting.
    DropDraft {
        draft: DraftId,
        mailbox: MailboxRef,
        /// The draft's `Message-ID`, without angle brackets.
        message_id: String,
    },
    /// Copy messages into the folder a label names, leaving them where they are.
    ///
    /// Resolved by the store to [`crate::ProtoOp::Copy`] with the label's name, which is the
    /// folder's path, as [`RemoteIntent::File`] is.
    ///
    /// Where the server does not say the copy's address (IMAP without `UIDPLUS`), nothing here
    /// can name the copy on the server, so it is not listed in the folder as a message there
    /// until that folder's next sync finds it by its identity.
    Copy {
        messages: Vec<MessageId>,
        label: LabelId,
    },
    /// Flag messages in a colour: starred, with the colour where the server can keep one.
    /// Resolved by the store to [`crate::ProtoOp::SetFlag`].
    SetFlag { messages: Vec<MessageId>, hue: Hue },
}

/// What [`Op::preview`] says an operation makes of a conversation.
#[derive(Debug, Clone, PartialEq)]
pub enum OpPreview {
    /// The conversation is gone.
    Gone,
    /// It is this.
    Becomes(Box<ThreadSummary>),
    /// The summary does not say enough to tell; the answer is the commit's.
    Unknown,
}

/// The result of applying an [`Op`], or of planning a folder change with [`crate::folder::plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Applied {
    /// What to write locally, right now.
    pub forward: Patch,
    /// What to write to undo it.
    ///
    /// Computed here rather than by a standalone `Op::invert()`, because an inverse needs the
    /// *prior* state: undoing `Label(x, In)` on a thread that already had `x` is a no-op, and
    /// undoing `Archive` depends on which mailboxes the thread was in.
    pub inverse: Patch,
    /// Remote work to queue, or `None` when this op is purely local — archiving under
    /// [`crate::ArchiveMeans::LocalOnly`], labelling under
    /// [`crate::ServerLabels::LocalOnly`], and snooze, pin, mute and follow-up always, which have no server
    /// representation at all. [`Op::Destroy`] always has one, whatever the capabilities: a
    /// message removed here and left on the server would come back with the next sync.
    pub remote: Option<RemoteIntent>,
}

impl Op {
    /// Apply this operation, producing the local mutation, its undo, and any remote work.
    ///
    /// Pure. `messages` must be every message of `thread`, because the derived fields of
    /// [`crate::ThreadSummary`] have to be rebuilt and a thread-level op fans out across them.
    ///
    /// `forward` and `inverse` each carry a **fresh** [`ChangeId`]. A `ChangeId` names one
    /// application event, not a reversible pair: the store records it in `pending_changes` to
    /// re-layer the change over incoming server truth, and applying the undo is a second,
    /// separate event that must be recordable, re-layerable and itself undoable. Sharing one
    /// id would make "which patch is this row" ambiguous the moment an undo is applied, and
    /// would collide with the already-recorded forward patch.
    ///
    /// `now` is unused. No op currently needs a timestamp: [`Snooze::Until`] and
    /// [`FollowUp::Until`] carry the instants the caller chose, and "has this snooze expired" is resolved against `now` at
    /// query time by [`crate::Filter::SnoozeDue`] rather than frozen in at apply time. The
    /// parameter stays because `now` is an argument everywhere below `mail_core::runtime`
    /// and because an op that does need one -- a send-later, a reminder -- is a plausible
    /// addition.
    pub fn apply(
        &self,
        target: &Target,
        thread: &Thread,
        messages: &[Message],
        caps: &AccountCaps,
        _now: Timestamp,
    ) -> Applied {
        let selected = select(target, messages);
        let id = thread.summary.id;

        // Snooze, pin, mute and follow-up are thread-level, so they need "is this thread in scope" rather than
        // a message list. Naming the thread targets it; naming any of its messages does too,
        // because there is no such thing as snoozing half a conversation.
        let thread_targeted = match target {
            Target::Threads(ids) => ids.contains(&id),
            Target::Messages(_) => !selected.is_empty(),
        };

        // Each `Change` is independent of the others -- one message's read flag, one message's
        // mailbox -- so `inverse` is built in the same order as `forward` rather than reversed.
        let (forward, inverse) = match self {
            Op::Archive => {
                let (mut forward, mut inverse) = archive(&selected);
                let prior = thread.summary.follow_up;
                let stays = messages
                    .iter()
                    .filter(|m| m.mailbox == MailboxRole::Inbox)
                    .any(|m| !selected.iter().any(|gone| gone.id == m.id));
                if !selected.is_empty() && !stays && prior != answered(prior) {
                    forward.push(Change::ThreadFollowUp(id, answered(prior)));
                    inverse.push(Change::ThreadFollowUp(id, prior));
                }
                (forward, inverse)
            }
            Op::Trash => move_into(&selected, MailboxRole::Trash),
            Op::Spam => move_into(&selected, MailboxRole::Spam),
            Op::Restore => restore(&selected),
            Op::RestoreFrom(role) => restore(&from_place(&selected, *role)),
            Op::SetRead(state) => set_read(&selected, *state),
            Op::SetStar(star) => set_star(&selected, *star),
            Op::Flag(hue) => set_flag(&selected, *hue),
            Op::Label(label, membership) => set_label(&selected, *label, *membership),
            Op::File(label) => file_into(&selected, *label),
            Op::FileFrom(role, label) => file_into(&from_place(&selected, *role), *label),
            Op::Copy(label) => set_label(&selected, *label, Membership::In),
            Op::Destroy => destroy(&selected),
            Op::SetSnooze(snooze) => {
                let prior = thread.summary.snooze;
                if thread_targeted && prior != *snooze {
                    (
                        vec![Change::ThreadSnooze(id, *snooze)],
                        vec![Change::ThreadSnooze(id, prior)],
                    )
                } else {
                    (Vec::new(), Vec::new())
                }
            }
            Op::SetPin(pin) => {
                let prior = thread.summary.pin;
                if thread_targeted && prior != *pin {
                    (
                        vec![Change::ThreadPin(id, *pin)],
                        vec![Change::ThreadPin(id, prior)],
                    )
                } else {
                    (Vec::new(), Vec::new())
                }
            }
            Op::SetMute(mute) => {
                let prior = thread.summary.mute;
                if thread_targeted && prior != *mute {
                    (
                        vec![Change::ThreadMute(id, *mute)],
                        vec![Change::ThreadMute(id, prior)],
                    )
                } else {
                    (Vec::new(), Vec::new())
                }
            }
            Op::SetFollowUp(follow_up) => {
                let prior = thread.summary.follow_up;
                if thread_targeted && prior != *follow_up {
                    (
                        vec![Change::ThreadFollowUp(id, *follow_up)],
                        vec![Change::ThreadFollowUp(id, prior)],
                    )
                } else {
                    (Vec::new(), Vec::new())
                }
            }
        };

        // Only changed messages need syncing: a no-op locally is a no-op remotely, and
        // queueing it would cost a round trip to tell the server what it already believes.
        //
        // Each message once, in the order first touched: `File` changes a message twice (its
        // mailbox and its label), and naming it twice would address it twice on the wire.
        let mut touched: Vec<MessageId> = Vec::new();
        for change in &forward {
            if let Change::MessageRead(m, _)
            | Change::MessageStar(m, _)
            | Change::MessageFlag(m, _)
            | Change::MessageMailbox(m, _)
            | Change::MessageLabel(m, _, _)
            | Change::MessageDelete(m) = change
                && !touched.contains(m)
            {
                touched.push(*m);
            }
        }

        let remote = if touched.is_empty() {
            None
        } else {
            self.remote_intent(touched, caps)
        };

        Applied {
            forward: Patch {
                id: ChangeId::generate(),
                changes: forward,
            },
            inverse: Patch {
                id: ChangeId::generate(),
                changes: inverse,
            },
            remote,
        }
    }

    /// What this operation makes of a whole conversation, from its summary alone: what a list can
    /// show at once, before the operation is written.
    ///
    /// Exact where the summary says enough, and then equal to the summary of the messages
    /// [`Op::apply`] leaves; [`OpPreview::Unknown`] where it does not. It takes the conversation
    /// whole ([`Target::Threads`]): what an operation does to some of its messages depends on
    /// which, and a summary does not say.
    pub fn preview(&self, summary: &ThreadSummary) -> OpPreview {
        let mut next = summary.clone();
        let filed = |role| MailboxSet::only(role);
        match self {
            Op::Archive => {
                if summary.mailboxes.contains(MailboxRole::Inbox) {
                    next.mailboxes = summary
                        .mailboxes
                        .without(MailboxRole::Inbox)
                        .with(MailboxRole::Archive);
                }
                next.follow_up = answered(summary.follow_up);
            }
            Op::Trash => next.mailboxes = filed(MailboxRole::Trash),
            Op::Spam => next.mailboxes = filed(MailboxRole::Spam),
            // Only what was filed into Trash, Archive or Spam comes back; Sent and Drafts stay.
            Op::Restore => {
                let away = BROUGHT_BACK;
                if away.iter().any(|role| summary.mailboxes.contains(*role)) {
                    next.mailboxes = away
                        .iter()
                        .fold(summary.mailboxes, |set, role| set.without(*role))
                        .with(MailboxRole::Inbox);
                }
            }
            Op::RestoreFrom(role) => {
                if !summary.mailboxes.contains(*role) {
                    return Op::Restore.preview(summary);
                }
                if BROUGHT_BACK.contains(role) {
                    next.mailboxes = summary.mailboxes.without(*role).with(MailboxRole::Inbox);
                }
            }
            Op::FileFrom(role, label) => {
                if !summary.mailboxes.contains(*role) {
                    return Op::File(*label).preview(summary);
                }
                next.mailboxes = summary.mailboxes.without(*role).with(MailboxRole::Archive);
                if !next.labels.contains(label) {
                    next.labels.push(*label);
                }
            }
            Op::File(label) => {
                let moved = FILED_TOGETHER
                    .into_iter()
                    .find(|roles| roles.iter().any(|role| summary.mailboxes.contains(*role)));
                next.mailboxes = moved.map_or(filed(MailboxRole::Archive), |roles| {
                    roles
                        .iter()
                        .fold(summary.mailboxes, |set, role| set.without(*role))
                        .with(MailboxRole::Archive)
                });
                if !next.labels.contains(label) {
                    next.labels.push(*label);
                }
            }
            Op::SetRead(read) => next.read = *read,
            // The colour left standing is the newest starred message's, which a summary does
            // not say once it is starred by this.
            Op::SetStar(Star::Starred) => return OpPreview::Unknown,
            Op::SetStar(star) => {
                next.star = *star;
                if *star == Star::Unstarred {
                    next.flag = Hue::Red;
                }
            }
            Op::Flag(hue) => {
                next.star = Star::Starred;
                next.flag = *hue;
            }
            Op::Copy(label) | Op::Label(label, Membership::In) => {
                if !next.labels.contains(label) {
                    next.labels.push(*label);
                }
            }
            Op::Label(label, Membership::Out) => next.labels.retain(|it| it != label),
            Op::SetSnooze(snooze) => next.snooze = *snooze,
            Op::SetPin(pin) => next.pin = *pin,
            Op::SetMute(mute) => next.mute = *mute,
            Op::SetFollowUp(follow_up) => next.follow_up = *follow_up,
            // Only what is in Trash or Spam goes. When that is all of it the conversation is
            // gone, and when none of it is nothing changes; between the two what is left has a
            // summary of its own that this does not know.
            Op::Destroy => {
                let goes = |role| matches!(role, MailboxRole::Trash | MailboxRole::Spam);
                if summary.mailboxes.iter().all(goes) {
                    return OpPreview::Gone;
                }
                if !summary.mailboxes.iter().any(goes) {
                    return OpPreview::Becomes(Box::new(summary.clone()));
                }
                return OpPreview::Unknown;
            }
        }
        OpPreview::Becomes(Box::new(next))
    }

    /// What, if anything, the server must be told — given what it is capable of.
    ///
    /// `None` means genuinely local: the capability says so, or the op has no server
    /// representation at all. This is the only consumer of `caps`, which is the whole reason
    /// `apply` takes it.
    fn remote_intent(&self, messages: Vec<MessageId>, caps: &AccountCaps) -> Option<RemoteIntent> {
        // Takes `messages` rather than capturing it: each arm consumes the vector once, and
        // a capturing closure would move it before the match could choose an arm.
        let mailbox = |messages: Vec<MessageId>, role: MailboxRole| match caps.archive {
            // Nothing to say: the server has no notion of where this message is filed.
            ArchiveMeans::LocalOnly => None,
            ArchiveMeans::DropInbox | ArchiveMeans::MoveToFolder(_) => {
                Some(RemoteIntent::SetMailbox { messages, role })
            }
        };
        match self {
            Op::Archive => mailbox(messages, MailboxRole::Archive),
            Op::Trash => mailbox(messages, MailboxRole::Trash),
            Op::Spam => mailbox(messages, MailboxRole::Spam),
            Op::Restore | Op::RestoreFrom(_) => mailbox(messages, MailboxRole::Inbox),
            Op::SetRead(state) => Some(RemoteIntent::SetFlags {
                messages,
                read: Some(*state),
                star: None,
            }),
            Op::SetStar(star) => Some(RemoteIntent::SetFlags {
                messages,
                read: None,
                star: Some(*star),
            }),
            Op::Flag(hue) => Some(RemoteIntent::SetFlag {
                messages,
                hue: *hue,
            }),
            Op::Label(label, membership) => match caps.labels {
                ServerLabels::LocalOnly => None,
                ServerLabels::Supported | ServerLabels::Keywords => {
                    let (add, remove) = match membership {
                        Membership::In => (vec![*label], Vec::new()),
                        Membership::Out => (Vec::new(), vec![*label]),
                    };
                    Some(RemoteIntent::SetLabels {
                        messages,
                        add,
                        remove,
                    })
                }
            },
            // Where a message is filed decides both halves, so it follows archiving: nothing to
            // say to a server that has no notion of where a message is.
            Op::File(label) | Op::FileFrom(_, label) => match caps.archive {
                ArchiveMeans::LocalOnly => None,
                ArchiveMeans::DropInbox | ArchiveMeans::MoveToFolder(_) => {
                    Some(RemoteIntent::File {
                        messages,
                        label: *label,
                    })
                }
            },
            // As filing: a server with no notion of where a message is has nowhere to copy it.
            Op::Copy(label) => match caps.archive {
                ArchiveMeans::LocalOnly => None,
                ArchiveMeans::DropInbox | ArchiveMeans::MoveToFolder(_) => {
                    Some(RemoteIntent::Copy {
                        messages,
                        label: *label,
                    })
                }
            },
            // Whatever the account files locally, the server holds the message until it is told:
            // left there, the next sync would bring it back into Trash.
            Op::Destroy => Some(RemoteIntent::Destroy { messages }),
            // None has any server representation: they are this app's own state.
            Op::SetSnooze(_) | Op::SetPin(_) | Op::SetMute(_) | Op::SetFollowUp(_) => None,
        }
    }

    /// This operation without its payload.
    pub fn kind(&self) -> OpKind {
        match self {
            Op::Archive => OpKind::Archive,
            Op::Trash => OpKind::Trash,
            Op::Restore | Op::RestoreFrom(_) => OpKind::Restore,
            Op::Spam => OpKind::Spam,
            Op::SetRead(ReadState::Read) => OpKind::MarkRead,
            Op::SetRead(ReadState::Unread) => OpKind::MarkUnread,
            Op::SetStar(Star::Starred) => OpKind::Star,
            Op::SetStar(Star::Unstarred) => OpKind::Unstar,
            // A flag in a colour is a star, said in more detail.
            Op::Flag(_) => OpKind::Star,
            Op::Label(_, Membership::In) => OpKind::AddLabel,
            Op::Label(_, Membership::Out) => OpKind::RemoveLabel,
            Op::SetSnooze(_) => OpKind::Snooze,
            Op::SetPin(_) => OpKind::Pin,
            Op::SetMute(_) => OpKind::Mute,
            Op::SetFollowUp(_) => OpKind::FollowUp,
            Op::Destroy => OpKind::Destroy,
            // Filing is archiving into a named place: the row leaves the inbox the same way.
            Op::File(_) | Op::FileFrom(..) => OpKind::Archive,
            // Copying is labelling with a folder: the row stays, and gains a place.
            Op::Copy(_) => OpKind::AddLabel,
        }
    }
}

/// Report what `messages` hold that was received as phishing: the mark that keeps links and
/// pictures off, and `$Phishing` for the server. `already` are those reported before, which
/// taking this back leaves reported. Moving the conversation to Junk is [`Op::Spam`]'s.
///
/// The person's own sent mail and drafts are nobody's attempt on them and are left alone.
pub fn report_phishing(messages: &[Message], already: &[MessageId]) -> Applied {
    let fresh: Vec<MessageId> = messages
        .iter()
        .filter(|m| !matches!(m.mailbox, MailboxRole::Sent | MailboxRole::Drafts))
        .map(|m| m.id)
        .filter(|id| !already.contains(id))
        .collect();
    let patch = |report| Patch {
        id: ChangeId::generate(),
        changes: fresh
            .iter()
            .map(|id| Change::MessageReport(*id, report))
            .collect(),
    };
    Applied {
        forward: patch(Report::Phishing),
        inverse: patch(Report::Withdrawn),
        remote: (!fresh.is_empty()).then(|| RemoteIntent::SetKeyword {
            messages: fresh.clone(),
            keyword: Keyword::Phishing,
            membership: Membership::In,
        }),
    }
}

/// Take back the report of those of `messages` that are `reported`: the mark goes, and so does
/// `$Phishing` on the server. Taking this back reports them again. Where the conversation is, and
/// what the junk filter learned, are Not Spam's.
pub fn withdraw_report(messages: &[Message], reported: &[MessageId]) -> Applied {
    let held: Vec<MessageId> = messages
        .iter()
        .map(|m| m.id)
        .filter(|id| reported.contains(id))
        .collect();
    let patch = |report| Patch {
        id: ChangeId::generate(),
        changes: held
            .iter()
            .map(|id| Change::MessageReport(*id, report))
            .collect(),
    };
    Applied {
        forward: patch(Report::Withdrawn),
        inverse: patch(Report::Phishing),
        remote: (!held.is_empty()).then(|| RemoteIntent::SetKeyword {
            messages: held.clone(),
            keyword: Keyword::Phishing,
            membership: Membership::Out,
        }),
    }
}

/// The messages this target names, in the order `messages` holds them.
///
/// [`Target::Threads`] fans out: naming a thread names every message in it, which is why
/// `apply` is given the messages at all. [`Target::Messages`] acts on exactly what it names,
/// so a target may select a subset of a thread, or -- when it names another thread entirely --
/// none of it.
fn select<'m>(target: &Target, messages: &'m [Message]) -> Vec<&'m Message> {
    match target {
        Target::Threads(ids) => messages
            .iter()
            .filter(|m| ids.contains(&m.thread))
            .collect(),
        Target::Messages(ids) => messages.iter().filter(|m| ids.contains(&m.id)).collect(),
    }
}

/// File every selected message under `role`, remembering where each one came *from*.
///
/// The inverse is per message, not per op: a thread whose messages sit in `Inbox` and `Sent`
/// goes to Trash as one role but comes back as two. Collapsing that to a single "put it back in the
/// inbox" silently moves the user's sent mail.
fn move_into(selected: &[&Message], role: MailboxRole) -> (Vec<Change>, Vec<Change>) {
    let mut forward = Vec::new();
    let mut inverse = Vec::new();
    for m in selected {
        // A message already filed there is untouched, so undoing does not move it either.
        if m.mailbox != role {
            forward.push(Change::MessageMailbox(m.id, role));
            inverse.push(Change::MessageMailbox(m.id, m.mailbox));
        }
    }
    (forward, inverse)
}

/// The reminder `prior` is once nothing of its conversation is left in the inbox: one that came back with no reply is
/// answered, or it would stay at the top of the inbox for the reply still in Sent. One still
/// waiting waits on.
fn answered(prior: FollowUp) -> FollowUp {
    match prior {
        FollowUp::Returned { .. } => FollowUp::Inactive,
        FollowUp::Until { .. } | FollowUp::Inactive => prior,
    }
}

/// File every selected message that is in the inbox under Archive, and nothing else.
///
/// A conversation in the inbox may hold the user's reply in Sent, and mail they deleted or made
/// spam: clearing it from the inbox takes none of those back out of where they are.
fn archive(selected: &[&Message]) -> (Vec<Change>, Vec<Change>) {
    let inbox = placed_in(selected, &[MailboxRole::Inbox]);
    move_into(&inbox, MailboxRole::Archive)
}

/// The places mail is brought back to the inbox from.
const BROUGHT_BACK: [MailboxRole; 3] =
    [MailboxRole::Trash, MailboxRole::Archive, MailboxRole::Spam];

/// What of a conversation goes into a folder: what it has in the first of these it is in.
const FILED_TOGETHER: [&[MailboxRole]; 3] = [
    &[MailboxRole::Inbox, MailboxRole::Archive],
    &[MailboxRole::Trash],
    &[MailboxRole::Spam],
];

/// Those of `selected` in `role`, or all of them when none is.
fn from_place<'a>(selected: &[&'a Message], role: MailboxRole) -> Vec<&'a Message> {
    let there = placed_in(selected, &[role]);
    if there.is_empty() {
        selected.to_vec()
    } else {
        there
    }
}

/// Those of `selected` that are in one of `roles`.
fn placed_in<'a>(selected: &[&'a Message], roles: &[MailboxRole]) -> Vec<&'a Message> {
    selected
        .iter()
        .copied()
        .filter(|m| roles.contains(&m.mailbox))
        .collect()
}

/// File the selected messages into the folder `label` names: out to Archive, and into the label.
///
/// Only those of [`FILED_TOGETHER`]: a reply stays in Sent, and what was deleted or made spam stays
/// there, unless the conversation is nowhere else. Mail only ever sent is filed as it is.
///
/// Both halves are undone per message, and each only where it changed something — a message
/// already archived keeps its place on undo, and one that already had the label keeps it.
fn file_into(selected: &[&Message], label: LabelId) -> (Vec<Change>, Vec<Change>) {
    let filed = FILED_TOGETHER
        .into_iter()
        .map(|roles| placed_in(selected, roles))
        .find(|there| !there.is_empty())
        .unwrap_or_else(|| selected.to_vec()); // only in Sent or Drafts
    let (mut forward, mut inverse) = move_into(&filed, MailboxRole::Archive);
    let (labelled, unlabelled) = set_label(&filed, label, Membership::In);
    forward.extend(labelled);
    inverse.extend(unlabelled);
    (forward, inverse)
}

/// Remove every selected message that is in Trash or Spam, and nothing else.
///
/// Per message, like every other op: a conversation in Trash may hold the user's own reply in
/// Sent, and that reply is not the user's to lose by emptying Trash. A message anywhere but Trash
/// and Spam is refused by being left out, so an op that selects none of them changes nothing and
/// queues nothing. The inverse is always empty: nothing puts a destroyed message back.
fn destroy(selected: &[&Message]) -> (Vec<Change>, Vec<Change>) {
    let forward = selected
        .iter()
        .filter(|m| matches!(m.mailbox, MailboxRole::Trash | MailboxRole::Spam))
        .map(|m| Change::MessageDelete(m.id))
        .collect();
    (forward, Vec::new())
}

/// Bring filed-away messages back to the inbox.
///
/// `Trash`, `Archive` and `Spam` are the three roles a message is filed *into*; restore is the
/// only way back out of any of them, `Spam` included. `Sent` and `Drafts` are left alone: they
/// record where a message came from rather than where the user put it, and moving them to the
/// inbox would lose that, irreversibly from the server's point of view.
fn restore(selected: &[&Message]) -> (Vec<Change>, Vec<Change>) {
    let mut forward = Vec::new();
    let mut inverse = Vec::new();
    for m in selected {
        if BROUGHT_BACK.contains(&m.mailbox) {
            forward.push(Change::MessageMailbox(m.id, MailboxRole::Inbox));
            inverse.push(Change::MessageMailbox(m.id, m.mailbox));
        }
    }
    (forward, inverse)
}

/// Set every selected message to `state`, remembering each message's own prior value, so that
/// undoing "mark all read" over a half-read thread restores the halves.
fn set_read(selected: &[&Message], state: ReadState) -> (Vec<Change>, Vec<Change>) {
    let mut forward = Vec::new();
    let mut inverse = Vec::new();
    for m in selected {
        if m.read != state {
            forward.push(Change::MessageRead(m.id, state));
            inverse.push(Change::MessageRead(m.id, m.read));
        }
    }
    (forward, inverse)
}

/// As [`set_read`], for the star flag.
///
/// Unstarring also puts a coloured flag's colour back to red, as the server's colour keywords
/// are cleared with `\Flagged`: a star set again later, from anywhere, is a red one.
fn set_star(selected: &[&Message], star: Star) -> (Vec<Change>, Vec<Change>) {
    let mut forward = Vec::new();
    let mut inverse = Vec::new();
    for m in selected {
        if m.star != star {
            forward.push(Change::MessageStar(m.id, star));
            inverse.push(Change::MessageStar(m.id, m.star));
        }
        if star == Star::Unstarred && m.flag != Hue::Red {
            forward.push(Change::MessageFlag(m.id, Hue::Red));
            inverse.push(Change::MessageFlag(m.id, m.flag));
        }
    }
    (forward, inverse)
}

/// Star every selected message and give its flag `hue`, remembering each one's own star and
/// colour, so undoing an orange flag over a thread with one red flag leaves that one red.
fn set_flag(selected: &[&Message], hue: Hue) -> (Vec<Change>, Vec<Change>) {
    let mut forward = Vec::new();
    let mut inverse = Vec::new();
    for m in selected {
        if m.star != Star::Starred {
            forward.push(Change::MessageStar(m.id, Star::Starred));
            inverse.push(Change::MessageStar(m.id, m.star));
        }
        if m.flag != hue {
            forward.push(Change::MessageFlag(m.id, hue));
            inverse.push(Change::MessageFlag(m.id, m.flag));
        }
    }
    (forward, inverse)
}

/// Move `label` in or out of every selected message's label list.
///
/// A message that is already on the wanted side contributes nothing to `forward` **and
/// nothing to `inverse`**. This is the case a standalone `Op::invert()` cannot get right:
/// adding a label the user already applied is a no-op, and undoing it must not strip a label
/// they had before the op ran.
///
/// A message's label list is a *set*; the order of [`Message::labels`] carries no meaning, so
/// an undo restores membership rather than position.
fn set_label(
    selected: &[&Message],
    label: LabelId,
    membership: Membership,
) -> (Vec<Change>, Vec<Change>) {
    let mut forward = Vec::new();
    let mut inverse = Vec::new();
    for m in selected {
        let present = m.labels.contains(&label);
        let wanted = membership == Membership::In;
        if present != wanted {
            forward.push(Change::MessageLabel(m.id, label, membership));
            inverse.push(Change::MessageLabel(m.id, label, membership.flip()));
        }
    }
    (forward, inverse)
}
