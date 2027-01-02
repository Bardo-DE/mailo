//! What happens to a conversation when it is archived, starred, labelled, snoozed or moved, and
//! how that is taken back: decisions over values, ending in a [`Commit`] for the store to write.
//!
//! [`act`] wraps `Op::apply` with what a commit needs besides the patch: whether the account has a
//! server to tell, what its server was last seen to support, and what the junk filter is to learn.
//! [`take_back`] reads the outbox as a list of what is waiting and decides what puts an act back,
//! and what leaves the outbox with it.

use crate::accounts::{Account, Accounts};
use crate::conversation::{Whereabouts, offers};
use crate::own::Own;
use crate::undo::{Undo, moves, reverse_intents};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    AccountCaps, ArchiveMeans, Change, ChangeId, Commit, Condstore, ExpungeMeans, Filing,
    FolderRoles, Judged, Label, LabelId, LabelOrigin, MailboxRole, MailboxSet, Membership, Message,
    MessageId, MoveExt, Op, OpKind, OutboxId, Patch, ProtoOp, Queue, RemoteIntent, Resolve, Row,
    ServerLabels, ServerThreads, Snooze, Supported, Target, Thread, ThreadSummary, Unplaced,
    WatchMode,
};
use std::collections::BTreeMap;

/// What the server was last seen to support, or, before the first sync, nothing: a change is then
/// made here alone and the server hears nothing, rather than hearing a guess.
pub fn local_caps(now: Timestamp) -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: Default::default(),
        observed_at: now,
    }
}

/// `account`'s capabilities as an act sees them: what its server was last seen to support, and
/// [`local_caps`] where nothing has connected.
pub fn caps_here(accounts: &Accounts, account: &AccountId, now: Timestamp) -> AccountCaps {
    accounts
        .caps_of(account)
        .cloned()
        .unwrap_or_else(|| local_caps(now))
}

/// A conversation and every message in it.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadView {
    pub thread: Thread,
    pub messages: Vec<Message>,
}

impl ThreadView {
    /// The conversation as it stands once `patch` is written: what a patch says of its messages
    /// and of the conversation's own state, and the summary derived again from them. A change
    /// that is about anything else (a label made, a draft, a folder) leaves it as it was.
    pub fn apply(&mut self, patch: &Patch) {
        let id = self.thread.summary.id;
        for change in &patch.changes {
            match change {
                Change::MessageRead(m, read) => {
                    if let Some(m) = self.message_mut(*m) {
                        m.read = *read;
                    }
                }
                Change::MessageStar(m, star) => {
                    if let Some(m) = self.message_mut(*m) {
                        m.star = *star;
                    }
                }
                Change::MessageMark(m, mark, membership) => {
                    if let Some(m) = self.message_mut(*m) {
                        m.marks = m.marks.set(*mark, *membership);
                    }
                }
                Change::MessageFlag(m, hue) => {
                    if let Some(m) = self.message_mut(*m) {
                        m.flag = *hue;
                    }
                }
                Change::MessageMailbox(m, role) => {
                    if let Some(m) = self.message_mut(*m) {
                        m.mailbox = *role;
                    }
                }
                Change::MessageLabel(m, label, Membership::In) => {
                    if let Some(m) = self.message_mut(*m)
                        && !m.labels.contains(label)
                    {
                        m.labels.push(*label);
                    }
                }
                Change::MessageLabel(m, label, Membership::Out) => {
                    if let Some(m) = self.message_mut(*m) {
                        m.labels.retain(|it| it != label);
                    }
                }
                Change::ThreadSnooze(t, snooze) if *t == id => self.thread.summary.snooze = *snooze,
                Change::ThreadPin(t, pin) if *t == id => self.thread.summary.pin = *pin,
                Change::ThreadMute(t, mute) if *t == id => self.thread.summary.mute = *mute,
                Change::ThreadFollowUp(t, follow_up) if *t == id => {
                    self.thread.summary.follow_up = *follow_up;
                }
                _ => {}
            }
        }
        if !self.messages.is_empty() {
            let kept = &self.thread.summary;
            self.thread.summary = mail_domain::ThreadSummary::derive(
                id,
                &self.messages,
                kept.snooze,
                kept.pin,
                kept.mute,
                kept.follow_up,
            );
        }
    }

    fn message_mut(&mut self, id: MessageId) -> Option<&mut Message> {
        self.messages.iter_mut().find(|m| m.id == id)
    }
}

/// What an act is decided over: the conversation as it stands, the accounts, and the labels of the
/// account the conversation is on.
#[derive(Debug, Clone, Copy)]
pub struct ActSnapshot<'a> {
    pub view: &'a ThreadView,
    pub accounts: &'a Accounts,
    /// Every label of the conversation's account: an act names no other, and the one that marks
    /// junk is what is taken off to say Not Spam.
    pub labels: &'a [Label],
}

/// One operation on a conversation, or some of its messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Act {
    pub target: Target,
    pub op: Op,
}

/// What an act came to: what to write, and what takes it back.
#[derive(Debug, Clone, PartialEq)]
pub struct Acted {
    pub commit: Commit,
    pub undo: Undo,
}

/// Why something asked of mail was not done. Nothing changed, here or on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("it is no longer here")]
    Gone,
    /// Doing it would change nothing.
    #[error("it is so already")]
    Already,
    /// It is not where this can be done to it ([`crate::conversation::offers`]).
    #[error("{}", not_offered(*.0))]
    NotOffered(OpKind),
    #[error("that label belongs to another account")]
    LabelElsewhere,
    /// Mail is moved and copied into folders where the server has them, and a label made here is
    /// none there.
    #[error("its server has no folder of that name; mail can only be labelled with it")]
    NoFolder,
    /// Only what is in Trash or Spam is deleted for good.
    #[error("nothing in it is in Trash or Spam")]
    NothingToDelete,
    /// The server has it by now, or cannot be told the reverse.
    #[error("it can no longer be taken back")]
    TooLate,
    /// The account it is on is not among those that could be read, so what its server would have
    /// to be told is not known.
    #[error("the account it is on couldn’t be read")]
    UnknownAccount,
}

impl Refused {
    /// Whether what was asked holds anyway, or was never for this one: among several chosen
    /// together it is passed over without a word.
    pub fn passed_over(self) -> bool {
        matches!(self, Refused::Already | Refused::NotOffered(_))
    }
}

fn not_offered(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Archive => "only mail in the inbox can be archived",
        OpKind::Restore => "only mail in Archive, Trash or Spam can go back to the inbox",
        OpKind::Spam => "your own mail isn’t made spam",
        _ => "that can’t be done where it is",
    }
}

/// Decide `act`, or say why it is refused.
///
/// The commit is the operation's patch, its server half when the account has a server, and what
/// the junk filter learns: Spam and Not Spam teach it, as Mail's Junk and Not Junk do, from the
/// messages as they were, since what is learned is what they said and not where they went.
pub fn act(snapshot: &ActSnapshot<'_>, act: &Act, now: Timestamp) -> Result<Acted, Refused> {
    let ActSnapshot {
        view,
        accounts,
        labels,
    } = *snapshot;
    let account = view
        .messages
        .first()
        .map(|m| m.account.clone())
        .ok_or(Refused::Gone)?;
    let on = accounts.get(&account).ok_or(Refused::UnknownAccount)?;
    admits(view, act, labels)?;
    // What the server actually supports, which is the only thing that decides whether an
    // operation gets a `RemoteIntent` at all: `Op::remote_intent` is the sole consumer of `caps`,
    // and under `ArchiveMeans::LocalOnly` it returns `None` for Archive and Trash. Defaults in
    // place of the stored capabilities would change nothing on the server, and the conversation
    // would come back on the next full sync.
    let caps = caps_here(accounts, &account, now);
    if let Op::File(label) | Op::FileFrom(_, label) | Op::Copy(label) = &act.op
        && Filing::of(&on.plan.incoming, &caps) == Filing::Folders
        && labels
            .iter()
            .any(|known| known.id == *label && known.origin == LabelOrigin::User)
    {
        return Err(Refused::NoFolder);
    }
    let mut acted =
        applied(view, act, &caps, accounts.has_server(&account), now).ok_or(Refused::Gone)?;
    if acted.commit.forward.changes.is_empty() {
        return Err(match act.op {
            Op::Destroy => Refused::NothingToDelete,
            _ => Refused::Already,
        });
    }
    if matches!(act.op, Op::Restore | Op::RestoreFrom(_)) {
        acted = sent_to_sent(acted, view, on);
    }
    if let Some((judged, messages)) = taught_by(&act.op, &view.messages, junk_label(labels)) {
        let own = own_of(on);
        for message in messages {
            acted.commit.rows.push(Row::JunkTaught {
                account: message.account.clone(),
                message: message.id,
                words: crate::junk::words(message),
                judged,
            });
            // Junk often claims to be from the person it is sent to, so what is said of their
            // own mail says nothing of the sender.
            if message
                .from
                .as_ref()
                .is_some_and(|from| !own.includes(&from.email))
            {
                acted.commit.rows.push(Row::JunkSender {
                    message: message.id,
                    judged,
                });
            }
        }
    }
    Ok(acted)
}

/// The addresses `on` sends as.
fn own_of(on: &Account) -> Own {
    Own::new(
        on.plan
            .identities
            .iter()
            .map(|identity| identity.from.email.clone())
            // An account address that is no address is not one mail was sent from.
            .chain(on.address.parse().ok()),
    )
}

/// `acted`, which brings mail back to the inbox, with what the person wrote themselves going back
/// to Sent instead. Trash and Spam take a conversation with its replies, which came from Sent;
/// what is in Archive came from the inbox, and goes back there.
fn sent_to_sent(mut acted: Acted, view: &ThreadView, on: &Account) -> Acted {
    let own = own_of(on);
    let sent: Vec<MessageId> = view
        .messages
        .iter()
        .filter(|m| matches!(m.mailbox, MailboxRole::Trash | MailboxRole::Spam))
        .filter(|m| is_sent(m, &own))
        .map(|m| m.id)
        .collect();
    for change in &mut acted.commit.forward.changes {
        if let Change::MessageMailbox(message, role @ MailboxRole::Inbox) = change
            && sent.contains(message)
        {
            *role = MailboxRole::Sent;
        }
    }
    acted.undo.forward = acted.commit.forward.clone();
    let forward = &acted.commit.forward;
    acted.commit.queue = acted
        .commit
        .queue
        .iter()
        .flat_map(|queue| {
            in_parts(moves(forward), &queue.undo)
                .into_iter()
                .map(|(intent, undo)| Queue {
                    intent,
                    undo,
                    ..queue.clone()
                })
        })
        .collect();
    acted
}

/// Whether `message` is one the person sent from an account whose addresses are `own`: from one of
/// them, and to none of them. Mail written to oneself arrived like any other.
fn is_sent(message: &Message, own: &Own) -> bool {
    message
        .from
        .as_ref()
        .is_some_and(|from| own.includes(&from.email))
        && !message
            .to
            .iter()
            .chain(&message.cc)
            .chain(&message.bcc)
            .any(|to| own.includes(&to.email))
}

/// Each of `intents` with its part of `undo`, what puts the local change back should the server
/// refuse it: the changes to the messages it names. What `undo` says of anything else goes with
/// the first. One intent takes the patch whole.
fn in_parts(intents: Vec<RemoteIntent>, undo: &Patch) -> Vec<(RemoteIntent, Patch)> {
    if intents.len() < 2 {
        return intents
            .into_iter()
            .map(|intent| (intent, undo.clone()))
            .collect();
    }
    intents
        .into_iter()
        .enumerate()
        .map(|(nth, intent)| {
            let changes = undo
                .changes
                .iter()
                .filter(|change| match message_of(change) {
                    Some(message) => moved_by(&intent).contains(&message),
                    None => nth == 0,
                })
                .cloned()
                .collect();
            let id = ChangeId::generate();
            (intent, Patch { id, changes })
        })
        .collect()
}

/// The messages a move names. Only a move is told in more parts than one ([`reverse_intents`]).
fn moved_by(intent: &RemoteIntent) -> &[MessageId] {
    match intent {
        RemoteIntent::SetMailbox { messages, .. } => messages,
        _ => &[],
    }
}

/// The label among an account's `labels` that marks junk, if it has one.
pub fn junk_label(labels: &[Label]) -> Option<LabelId> {
    labels
        .iter()
        .find(|label| label.name.eq_ignore_ascii_case(crate::junk::JUNK_LABEL))
        .map(|label| label.id)
}

/// Whether `act` may be done to what it is on, as it stands: the messages are there, a move is
/// one their place offers, and a label is one of their own account's.
fn admits(view: &ThreadView, act: &Act, labels: &[Label]) -> Result<(), Refused> {
    let mailboxes: MailboxSet = match &act.target {
        Target::Threads(_) => view.thread.summary.mailboxes,
        Target::Messages(ids) => view
            .messages
            .iter()
            .filter(|message| ids.contains(&message.id))
            .map(|message| message.mailbox)
            .collect(),
    };
    if mailboxes.is_empty() {
        return Err(Refused::Gone);
    }
    let here = Whereabouts::of(mailboxes);
    let moves = |kind, there| {
        let summary = ThreadSummary {
            mailboxes,
            ..view.thread.summary.clone()
        };
        if offers(&summary, kind) {
            Ok(())
        } else if here == there {
            Err(Refused::Already)
        } else {
            Err(Refused::NotOffered(kind))
        }
    };
    let leaves = |places: &[MailboxRole]| places.iter().any(|place| mailboxes.contains(*place));
    match &act.op {
        Op::Archive => moves(OpKind::Archive, Whereabouts::Archive),
        // What of it is elsewhere still goes, whichever place counts as where it is: Archive lists
        // what it holds of a conversation that has one message in Trash.
        Op::Trash if leaves(&[MailboxRole::Archive, MailboxRole::Spam]) => Ok(()),
        Op::Trash => moves(OpKind::Trash, Whereabouts::Trash),
        Op::Spam if leaves(&[MailboxRole::Archive]) => Ok(()),
        Op::Spam => moves(OpKind::Spam, Whereabouts::Spam),
        Op::RestoreFrom(role @ (MailboxRole::Archive | MailboxRole::Trash | MailboxRole::Spam))
            if mailboxes.contains(*role) =>
        {
            Ok(())
        }
        Op::Restore | Op::RestoreFrom(_) => moves(OpKind::Restore, Whereabouts::Inbox),
        Op::Label(label, _) | Op::File(label) | Op::FileFrom(_, label) | Op::Copy(label) => labels
            .iter()
            .any(|known| known.id == *label)
            .then_some(())
            .ok_or(Refused::LabelElsewhere),
        _ => Ok(()),
    }
}

/// What `act` does to the conversation in `view`, under `caps`: the operation's patch and, when
/// `has_server`, its server half, with nothing the junk filter learns. `None` for a conversation
/// that holds no message.
///
/// Local folders have no server half: their outbox is never drained, so nothing is put in it.
pub(crate) fn applied(
    view: &ThreadView,
    act: &Act,
    caps: &AccountCaps,
    has_server: bool,
    now: Timestamp,
) -> Option<Acted> {
    let account = view.messages.first().map(|m| m.account.clone())?;
    let mut applied = act
        .op
        .apply(&act.target, &view.thread, &view.messages, caps, now);
    end_passed_snooze(view, &mut applied.forward, &mut applied.inverse, now);
    let mut inverse = applied.inverse.clone();
    inverse
        .changes
        .extend(labels_left_behind(&act.op, view, caps, &applied.inverse));
    let undo = Undo {
        thread: Some(view.thread.summary.id),
        account: account.clone(),
        forward: applied.forward.clone(),
        inverse,
        remote: applied.remote.clone(),
        resend: None,
    };
    let commit = applied.into_commit(account, now, has_server);
    // A deletion is addressed before it is written, the rest after (`into_commit`); a message
    // that names nothing the server holds is made here alone.
    debug_assert!(
        commit
            .queue
            .iter()
            .all(|queue| queue.unplaced == Unplaced::Skip)
    );
    Some(Acted { commit, undo })
}

/// Ends a snooze whose time has passed when `forward` takes the last of the conversation out of the
/// inbox: the person has answered its coming back, so new mail in it later does not count as back
/// from that snooze. `inverse` gets the time again.
fn end_passed_snooze(view: &ThreadView, forward: &mut Patch, inverse: &mut Patch, now: Timestamp) {
    let snooze = view.thread.summary.snooze;
    if !matches!(snooze, Snooze::Until(at) if at <= now) {
        return;
    }
    let leaves = |message: &Message| {
        forward.changes.iter().any(|change| {
            matches!(change, Change::MessageMailbox(m, role)
                if *m == message.id && *role != MailboxRole::Inbox)
        })
    };
    let mut held = view
        .messages
        .iter()
        .filter(|message| message.mailbox == MailboxRole::Inbox)
        .peekable();
    if held.peek().is_some() && held.all(leaves) {
        let id = view.thread.summary.id;
        forward
            .changes
            .push(Change::ThreadSnooze(id, Snooze::Inactive));
        inverse.changes.push(Change::ThreadSnooze(id, snooze));
    }
}

/// The labels of the messages `op` moves to Trash or Spam, as changes that put them on again.
///
/// A server that keeps labels may take a message out of every other mailbox to move it there
/// (JMAP does), and the next sync then takes the labels off here. Taking the move back has to put
/// them back in both places.
fn labels_left_behind(
    op: &Op,
    view: &ThreadView,
    caps: &AccountCaps,
    inverse: &Patch,
) -> Vec<Change> {
    if !matches!(op, Op::Trash | Op::Spam) || caps.labels == ServerLabels::LocalOnly {
        return Vec::new();
    }
    view.messages
        .iter()
        .filter(|message| {
            inverse
                .changes
                .iter()
                .any(|change| matches!(change, Change::MessageMailbox(m, _) if *m == message.id))
        })
        .flat_map(|message| {
            message
                .labels
                .iter()
                .map(|label| Change::MessageLabel(message.id, *label, Membership::In))
        })
        .collect()
}

/// What puts those labels on again on the server, after the move back: one piece of work a label.
/// Refused, it takes the label off here, where the server then has it.
fn relabelled(entry: &Undo) -> Vec<Queue> {
    if !matches!(
        entry.remote,
        Some(RemoteIntent::SetMailbox {
            role: MailboxRole::Trash | MailboxRole::Spam,
            ..
        })
    ) {
        return Vec::new();
    }
    let mut by_label: BTreeMap<LabelId, Vec<MessageId>> = BTreeMap::new();
    for change in &entry.inverse.changes {
        if let Change::MessageLabel(message, label, Membership::In) = change {
            by_label.entry(*label).or_default().push(*message);
        }
    }
    by_label
        .into_iter()
        .map(|(label, messages)| Queue {
            undo: Patch {
                id: ChangeId::generate(),
                changes: messages
                    .iter()
                    .map(|m| Change::MessageLabel(*m, label, Membership::Out))
                    .collect(),
            },
            intent: RemoteIntent::SetLabels {
                messages,
                add: vec![label],
                remove: Vec::new(),
            },
            id: None,
            resolve: Resolve::AfterForward,
            unplaced: Unplaced::Skip,
        })
        .collect()
}

/// The messages `op` teaches the junk filter about, and what it teaches.
fn taught_by<'a>(
    op: &Op,
    messages: &'a [Message],
    junk_label: Option<LabelId>,
) -> Option<(Judged, Vec<&'a Message>)> {
    let picked: Vec<&Message> = match op {
        Op::Spam => return Some((Judged::Spam, messages.iter().collect())),
        // Brought back from another place that holds some of it, what is in Spam stays there.
        Op::RestoreFrom(role)
            if *role != MailboxRole::Spam && messages.iter().any(|m| m.mailbox == *role) =>
        {
            return None;
        }
        Op::Restore | Op::RestoreFrom(_) => messages
            .iter()
            .filter(|m| m.mailbox == MailboxRole::Spam)
            .collect(),
        // Taking the Junk label off is the way to say Not Spam for mail that was marked and not
        // moved ([`crate::junk::Treat::Mark`]).
        Op::Label(label, Membership::Out) if junk_label == Some(*label) => messages
            .iter()
            .filter(|m| m.labels.contains(label))
            .collect(),
        _ => return None,
    };
    (!picked.is_empty()).then_some((Judged::Ham, picked))
}

// ---------------------------------------------------------------------------------------
// Taking an act back
// ---------------------------------------------------------------------------------------

/// Work waiting in the outbox, as taking an act back sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub id: OutboxId,
    pub op: ProtoOp,
    /// What it puts back should the server refuse it.
    pub undo: Patch,
    /// The act that queued it, if one is named.
    pub forward: Option<mail_domain::UndoId>,
    pub attempts: u32,
}

/// What taking an act back is decided over.
#[derive(Debug, Clone, Copy)]
pub struct TakeBackSnapshot<'a> {
    pub accounts: &'a Accounts,
    /// Everything in the outbox, not only what is due: a later operation waiting out a retry or a
    /// credential is later all the same. In the order it was queued. Read only for an act that
    /// [`reads_queue`].
    pub waiting: &'a [Waiting],
    /// The label that marks junk on the act's account, if it has one.
    pub junk_label: Option<LabelId>,
}

/// Whether taking `entry` back depends on what is waiting in the outbox
/// ([`TakeBackSnapshot::waiting`]): only a move or a copy to a folder is looked for there.
pub fn reads_queue(entry: &Undo) -> bool {
    matches!(
        entry.remote,
        Some(RemoteIntent::File { .. } | RemoteIntent::Copy { .. })
    )
}

/// What puts `entry` back, or [`Refused::TooLate`] when it cannot be taken back and then nothing
/// is to change:
/// a reverse the server cannot be told is not taken back here either, or the two would disagree
/// until the next sync put the operation back without a word.
///
/// The commit is the inverse written like any other patch, the reverse queued for the server when
/// the operation had told it anything, a move or copy not yet sent taken out of the outbox, and
/// what the act taught the junk filter taken back.
pub fn take_back(
    snapshot: &TakeBackSnapshot<'_>,
    entry: &Undo,
    now: Timestamp,
) -> Result<Commit, Refused> {
    // A send to queue again is the window's to undo (`Undo::resend`).
    if entry.resend.is_some() {
        return Err(Refused::TooLate);
    }
    let has_server = snapshot.accounts.has_server(&entry.account);
    // A copy the server has made stays made (`reverse_intents`): taking the copy out of its folder
    // here would put it back at the next sync, so once it has left the outbox there is nothing to
    // take back.
    if matches!(entry.remote, Some(RemoteIntent::Copy { .. }))
        && has_server
        && queued_filing(snapshot.waiting, entry).is_none()
    {
        return Err(Refused::TooLate);
    }
    let reverse = entry
        .remote
        .as_ref()
        .filter(|_| has_server)
        .map(|remote| reverse_intents(remote, &entry.inverse))
        .unwrap_or_default(); // nothing was told, so nothing is untold
    let mut rows = Vec::new();
    if withdrawable(snapshot.waiting, entry) {
        rows.push(Row::Withdrawn {
            forward: entry.forward.id,
            inverse: entry.inverse.clone(),
        });
    }
    rows.extend(
        forgotten_by(entry, snapshot.junk_label)
            .into_iter()
            .map(|(judged, message)| Row::JunkForgotten {
                account: entry.account.clone(),
                message,
                judged,
            }),
    );
    Ok(Commit {
        account: entry.account.clone(),
        at: now,
        forward: entry.inverse.clone(),
        queue: in_parts(reverse, &entry.forward)
            .into_iter()
            .map(|(intent, undo)| Queue {
                intent,
                undo,
                id: None,
                resolve: Resolve::AfterForward,
                unplaced: Unplaced::Skip,
            })
            .chain(relabelled(entry).into_iter().filter(|_| has_server))
            .collect(),
        rows,
    })
}

/// What a gesture taught the junk filter, from the patch it applied: Spam taught that the messages
/// it moved into Spam are junk, and Not Spam, or taking the Junk label off, that the messages it
/// moved out of Spam or off that label are not.
fn forgotten_by(entry: &Undo, junk_label: Option<LabelId>) -> Vec<(Judged, MessageId)> {
    let was_spam: Vec<MessageId> = entry
        .inverse
        .changes
        .iter()
        .filter_map(|change| match change {
            Change::MessageMailbox(m, MailboxRole::Spam) => Some(*m),
            _ => None,
        })
        .collect();
    entry
        .forward
        .changes
        .iter()
        .filter_map(|change| match change {
            Change::MessageMailbox(m, MailboxRole::Spam) => Some((Judged::Spam, *m)),
            Change::MessageMailbox(m, _) if was_spam.contains(m) => Some((Judged::Ham, *m)),
            Change::MessageLabel(m, label, Membership::Out) if Some(*label) == junk_label => {
                Some((Judged::Ham, *m))
            }
            _ => None,
        })
        .collect()
}

/// Whether `waiting` is the work `entry`'s act queued: named by the act's patch, or, for work
/// queued before acts were named, by its undo being the act's inverse.
fn queued_by(waiting: &Waiting, entry: &Undo) -> bool {
    match waiting.forward {
        Some(named) => named == entry.forward.id,
        None => waiting.undo == entry.inverse,
    }
}

/// The queued move or copy `entry` made, while the server has not been tried with it. `None` once
/// it has been sent, has been tried and is waiting to retry, or was settled.
fn queued_filing<'a>(waiting: &'a [Waiting], entry: &Undo) -> Option<&'a Waiting> {
    let queued_as: fn(&ProtoOp) -> bool = match &entry.remote {
        Some(RemoteIntent::File { .. }) => |op| matches!(op, ProtoOp::File { .. }),
        Some(RemoteIntent::Copy { .. }) => |op| matches!(op, ProtoOp::Copy { .. }),
        _ => return None,
    };
    waiting.iter().find(|waiting| {
        queued_as(&waiting.op) && waiting.attempts == 0 && queued_by(waiting, entry)
    })
}

/// Whether a move or a copy to a folder, taken back before the server heard of it, is taken out of
/// the outbox too.
///
/// A filing has no reverse the server can be sent (`reverse_intents`), so once it has gone the
/// server keeps it filed. Until it has been tried, though, it is only a queued intention, and
/// leaving it queued would move the message on the next sync after the user said not to, and hold
/// its row out of the folder it is back in meanwhile, because a queued move is a message leaving.
/// Settled as refused, which drops the entry and puts back the same values the undo just wrote.
///
/// Not when anything queued after it acts on the same messages. Settling it refused writes its
/// undo, the state from before it, and drops its pending changes, and a later operation on those
/// messages was made on top of it: that operation's own undo and pending changes assume the move
/// is there. Rather than work out which of them survive it, the move is left queued and the server
/// keeps it filed.
fn withdrawable(waiting: &[Waiting], entry: &Undo) -> bool {
    let messages = match &entry.remote {
        Some(RemoteIntent::File { messages, .. }) | Some(RemoteIntent::Copy { messages, .. }) => {
            messages
        }
        _ => return false,
    };
    let Some(filing) = queued_filing(waiting, entry) else {
        return false;
    };
    let mut ours = messages.clone();
    ours.extend(messages_in(&filing.undo));
    !waiting
        .iter()
        .filter(|later| later.id > filing.id)
        .any(|later| touches(later, &ours, &filing.op))
}

/// The messages a patch writes to.
fn messages_in(patch: &Patch) -> Vec<MessageId> {
    patch.changes.iter().filter_map(message_of).collect()
}

/// The message a change is to, when it is to one.
fn message_of(change: &Change) -> Option<MessageId> {
    match change {
        Change::MessageRead(m, _)
        | Change::MessageStar(m, _)
        | Change::MessageFlag(m, _)
        | Change::MessageMark(m, _, _)
        | Change::MessageMailbox(m, _)
        | Change::MessageLabel(m, _, _)
        | Change::MessageDelete(m) => Some(*m),
        Change::MessageUpsert(message) => Some(message.id),
        _ => None,
    }
}

/// Whether a queued entry acts on any of `messages`, or on any server message `filing` names.
///
/// Its undo names the messages it changed here, and its operation the ones it will change there;
/// either is enough. An operation this cannot read counts as touching them, because guessing wrong
/// that way costs only a move the server is still sent.
fn touches(later: &Waiting, messages: &[MessageId], filing: &ProtoOp) -> bool {
    if messages_in(&later.undo)
        .iter()
        .any(|m| messages.contains(m))
    {
        return true;
    }
    let (ProtoOp::File { remotes: ours, .. } | ProtoOp::Copy { remotes: ours, .. }) = filing else {
        return true;
    };
    match &later.op {
        ProtoOp::SetFlags { remotes, .. }
        | ProtoOp::SetMailbox { remotes, .. }
        | ProtoOp::SetLabels { remotes, .. }
        | ProtoOp::File { remotes, .. }
        | ProtoOp::Copy { remotes, .. }
        | ProtoOp::SetKeyword { remotes, .. }
        | ProtoOp::Expunge { remotes }
        | ProtoOp::Destroy { remotes } => remotes.iter().any(|r| ours.contains(r)),
        // A new message, a sent one, a mailbox or a draft's copy on the server: none of them is a
        // message already held.
        ProtoOp::Append { .. }
        | ProtoOp::Submit { .. }
        | ProtoOp::Folder(_)
        | ProtoOp::KeepDraft { .. }
        | ProtoOp::DropDraft { .. } => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Account;
    use mail_domain::testing::{account, at, message, now};
    use mail_domain::{
        AccountPlan, AuthPlan, Endpoint, Incoming, Outgoing, ReadState, SaslMech, Star,
        ThreadSummary, Tls, Username,
    };

    fn plan(incoming: Incoming) -> AccountPlan {
        AccountPlan {
            address: "me@example.test".to_owned(),
            incoming,
            outgoing: Outgoing::Nowhere,
            auth: AuthPlan::Password {
                username: Username::SameAsAddress,
                sasl: vec![SaslMech::Plain],
            },
            identities: Vec::new(),
        }
    }

    fn imap() -> Incoming {
        Incoming::Imap(Endpoint {
            host: "imap.example.test".to_owned(),
            port: 993,
            tls: Tls::Implicit,
        })
    }

    fn folders() -> AccountCaps {
        AccountCaps {
            archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
            ..local_caps(at(0))
        }
    }

    fn view(n: u128) -> ThreadView {
        let m = message(n, "a@example.test", "hello", "cheap pills");
        let messages = vec![m];
        ThreadView {
            thread: Thread {
                summary: ThreadSummary::derive(
                    messages[0].thread,
                    &messages,
                    mail_domain::Snooze::Inactive,
                    mail_domain::Pin::Unpinned,
                    mail_domain::Mute::Unmuted,
                    mail_domain::FollowUp::Inactive,
                ),
                messages: vec![messages[0].id],
            },
            messages,
        }
    }

    fn label(id: LabelId, name: &str) -> Label {
        Label {
            id,
            account: account(),
            name: name.to_owned(),
            color: None,
            origin: mail_domain::LabelOrigin::User,
        }
    }

    /// The label a folder of the server's is.
    fn folder(id: LabelId, path: &str) -> Label {
        Label {
            origin: LabelOrigin::Provider,
            ..label(id, path)
        }
    }

    /// `op` on the conversation in `view`, whose account has `labels`.
    fn decide(
        accounts: &Accounts,
        view: &ThreadView,
        labels: &[Label],
        op: Op,
    ) -> Result<Acted, Refused> {
        let snapshot = ActSnapshot {
            view,
            accounts,
            labels,
        };
        let act = Act {
            target: Target::Threads(vec![view.thread.summary.id]),
            op,
        };
        super::act(&snapshot, &act, now())
    }

    /// `view` with its one message in `role`.
    fn within(mut view: ThreadView, role: MailboxRole) -> ThreadView {
        let id = view.messages[0].id;
        view.apply(&Patch {
            id: mail_domain::ChangeId::generate(),
            changes: vec![Change::MessageMailbox(id, role)],
        });
        view
    }

    #[test]
    fn a_snooze_that_ended_goes_when_the_conversation_leaves_the_inbox() {
        use mail_domain::Snooze;
        let accounts = accounts_with_server();
        let hour = jiff::SignedDuration::from_hours(1);
        // (its snooze, what is done, whether the snooze ends with it)
        let cases = [
            (now() - hour, Op::Archive, true),
            (now() - hour, Op::Trash, true),
            (now() - hour, Op::SetRead(ReadState::Unread), false),
            (now() + hour, Op::Archive, false),
        ];
        for (at, op, ends) in cases {
            let mut view = view(1);
            view.thread.summary.snooze = Snooze::Until(at);
            view.messages[0].read = ReadState::Read;
            let id = view.thread.summary.id;
            let acted = decide(&accounts, &view, &[], op.clone()).unwrap();
            assert_eq!(
                acted
                    .commit
                    .forward
                    .changes
                    .contains(&Change::ThreadSnooze(id, Snooze::Inactive)),
                ends,
                "{op:?} at {at}"
            );
            assert_eq!(
                acted
                    .undo
                    .inverse
                    .changes
                    .contains(&Change::ThreadSnooze(id, Snooze::Until(at))),
                ends,
                "undo of {op:?} at {at}"
            );
        }
    }

    #[test]
    fn what_a_place_does_not_offer_is_refused_with_why() {
        use MailboxRole::{Archive, Inbox, Sent, Spam, Trash};
        let accounts = accounts_with_server();
        let cases = [
            (Inbox, Op::Archive, None),
            (Archive, Op::Archive, Some(Refused::Already)),
            (
                Trash,
                Op::Archive,
                Some(Refused::NotOffered(OpKind::Archive)),
            ),
            (
                Sent,
                Op::Archive,
                Some(Refused::NotOffered(OpKind::Archive)),
            ),
            (Sent, Op::Spam, Some(Refused::NotOffered(OpKind::Spam))),
            (Spam, Op::Spam, Some(Refused::Already)),
            (Spam, Op::Restore, None),
            (Inbox, Op::Restore, Some(Refused::Already)),
            (
                Sent,
                Op::Restore,
                Some(Refused::NotOffered(OpKind::Restore)),
            ),
            (Trash, Op::Trash, Some(Refused::Already)),
            (Inbox, Op::Destroy, Some(Refused::NothingToDelete)),
            (Trash, Op::Destroy, None),
            (
                Inbox,
                Op::SetRead(ReadState::Unread),
                Some(Refused::Already),
            ),
        ];
        for (role, op, why) in cases {
            let view = within(view(1), role);
            assert_eq!(
                decide(&accounts, &view, &[], op.clone()).err(),
                why,
                "{op:?} in {role:?}"
            );
        }
    }

    /// Whatever a place's list offers for a conversation in two places is done when pressed there.
    #[test]
    fn what_a_list_offers_is_admitted() {
        use crate::conversation::{meant_in, seen_in};
        use MailboxRole::{Archive, Inbox, Spam, Trash};
        let accounts = accounts_with_server();
        for roles in [
            [Archive, Trash],
            [Archive, Spam],
            [Inbox, Trash],
            [Inbox, Spam],
            [Trash, Spam],
        ] {
            let mut view = view(1);
            let mut second = message(2, "a@example.test", "hello", "cheap pills");
            second.thread = view.thread.summary.id;
            view.thread.messages.push(second.id);
            view.messages.push(second);
            let placed = view.messages.iter().zip(roles);
            let changes = placed.map(|(m, role)| Change::MessageMailbox(m.id, role));
            let patch = Patch {
                id: mail_domain::ChangeId::generate(),
                changes: changes.collect(),
            };
            view.apply(&patch);
            assert!(
                roles
                    .iter()
                    .all(|r| view.thread.summary.mailboxes.contains(*r))
            );
            let on = mail_domain::On::Conversation(view.thread.summary.id);
            for place in roles {
                let seen = seen_in(Some(place), &view.thread.summary);
                for op in [Op::Archive, Op::Trash, Op::Spam, Op::Restore] {
                    if offers(&seen, op.kind()) {
                        let op = meant_in(Some(place), on, op);
                        let done = decide(&accounts, &view, &[], op.clone());
                        assert!(done.is_ok(), "{op:?} on {roles:?} in the list of {place:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_label_of_another_account_is_refused() {
        let accounts = accounts_with_server();
        let (ours, theirs) = (LabelId::generate(), LabelId::generate());
        let labels = [folder(ours, "Travel")];
        for op in [
            |id| Op::Label(id, Membership::In),
            |id| Op::Label(id, Membership::Out),
            Op::File,
            Op::Copy,
        ] {
            assert_eq!(
                decide(&accounts, &view(1), &labels, op(theirs)).err(),
                Some(Refused::LabelElsewhere)
            );
        }
        assert!(decide(&accounts, &view(1), &labels, Op::File(ours)).is_ok());
    }

    #[test]
    fn mail_is_filed_in_a_folder_of_its_server_and_only_labelled_with_a_label_made_here() {
        let accounts = accounts_with_server();
        let made_here = LabelId::generate();
        let labels = [label(made_here, "Someday")];
        for op in [Op::File, Op::Copy] {
            assert_eq!(
                decide(&accounts, &view(1), &labels, op(made_here)).err(),
                Some(Refused::NoFolder)
            );
        }
        let labelled = Op::Label(made_here, Membership::In);
        assert!(decide(&accounts, &view(1), &labels, labelled).is_ok());
    }

    #[test]
    fn mail_of_an_account_that_was_not_read_is_not_acted_on() {
        assert_eq!(
            decide(&Accounts::default(), &view(1), &[], Op::Archive).err(),
            Some(Refused::UnknownAccount)
        );
    }

    #[test]
    fn a_message_that_is_not_in_the_conversation_is_gone() {
        let accounts = accounts_with_server();
        let view = view(1);
        let snapshot = ActSnapshot {
            view: &view,
            accounts: &accounts,
            labels: &[],
        };
        let act = Act {
            target: Target::Messages(vec![MessageId::generate()]),
            op: Op::Archive,
        };
        assert_eq!(
            super::act(&snapshot, &act, now()).err(),
            Some(Refused::Gone)
        );
    }

    /// An account that has a server and has been seen to file into folders queues the move; one
    /// that keeps its mail here, or has not connected yet, makes the change here alone.
    #[test]
    fn the_server_is_told_only_by_an_account_that_has_one_and_has_been_seen() {
        let view = view(1);
        let table = [
            ("a server seen filing", Some(imap()), Some(folders()), true),
            ("a server not yet seen", Some(imap()), None, false),
            ("no server", Some(Incoming::Local), Some(folders()), false),
        ];
        for (what, incoming, caps, queued) in table {
            let accounts = Accounts::fixture([Account::new(
                account(),
                "me@example.test",
                plan(incoming.unwrap()),
                caps,
            )]);
            let done = decide(&accounts, &view, &[], Op::Archive).unwrap();
            assert_eq!(done.commit.queue.len(), usize::from(queued), "{what}");
            assert!(!done.commit.forward.changes.is_empty(), "{what}");
            assert_eq!(done.undo.forward, done.commit.forward, "{what}");
        }
    }

    /// Two received messages and a reply to them, one account's whole conversation.
    fn replied(places: [MailboxRole; 3], reply_to: &str) -> ThreadView {
        let mut it = view(1);
        let first = it.messages[0].clone();
        it.messages = vec![
            first.clone(),
            Message {
                from: Some("me@example.test".parse().unwrap()),
                to: vec![reply_to.parse().unwrap()],
                ..message(2, "me@example.test", "hello", "thanks")
            },
            message(3, "a@example.test", "hello", "welcome"),
        ];
        for (message, place) in it.messages.iter_mut().zip(places) {
            message.thread = first.thread;
            message.mailbox = place;
        }
        it.apply(&Patch {
            id: ChangeId::generate(),
            changes: Vec::new(),
        });
        it
    }

    /// Where each message of `view` is once `acted` is written.
    fn places(view: &ThreadView, acted: &Acted) -> Vec<MailboxRole> {
        let mut after = view.clone();
        after.apply(&acted.commit.forward);
        after.messages.iter().map(|m| m.mailbox).collect()
    }

    /// What the server is told, as the places and how many messages go to each.
    fn told(commit: &Commit) -> Vec<(MailboxRole, usize)> {
        commit
            .queue
            .iter()
            .map(|queue| match &queue.intent {
                RemoteIntent::SetMailbox { messages, role } => {
                    // Refused, each part puts back its own messages and no other's.
                    assert_eq!(messages_in(&queue.undo).len(), messages.len());
                    (*role, messages.len())
                }
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_deleted_reply_goes_back_to_sent_and_the_rest_to_the_inbox() {
        use MailboxRole::{Archive, Inbox, Sent, Spam, Trash};
        let accounts = accounts_with_server();
        let table = [
            (Trash, "a@example.test", Sent),
            (Spam, "a@example.test", Sent),
            // What is in Archive came from the inbox.
            (Archive, "a@example.test", Inbox),
            // Written to oneself, it arrived.
            (Trash, "me@example.test", Inbox),
        ];
        for (from, to, back) in table {
            let what = format!("{from:?} to {to}");
            let view = replied([from; 3], to);
            for op in [Op::Restore, Op::RestoreFrom(from)] {
                let acted = decide(&accounts, &view, &[], op).unwrap();
                assert_eq!(places(&view, &acted), [Inbox, back, Inbox], "{what}");
                assert_eq!(acted.undo.forward, acted.commit.forward, "{what}");
                let want = match back {
                    Sent => vec![(Inbox, 2), (Sent, 1)],
                    _ => vec![(Inbox, 3)],
                };
                assert_eq!(told(&acted.commit), want, "{what}");
            }
        }
    }

    /// Taking a deletion back tells the server of every place the messages came from, not only
    /// the one most of them did.
    #[test]
    fn a_deletion_taken_back_is_told_for_each_place() {
        use MailboxRole::{Archive, Inbox, Sent};
        let accounts = accounts_with_server();
        for (came, want) in [
            ([Inbox, Sent, Inbox], vec![(Inbox, 2), (Sent, 1)]),
            (
                [Inbox, Sent, Archive],
                vec![(Inbox, 1), (Archive, 1), (Sent, 1)],
            ),
        ] {
            let view = replied(came, "a@example.test");
            let acted = decide(&accounts, &view, &[], Op::Trash).unwrap();
            let snapshot = TakeBackSnapshot {
                accounts: &accounts,
                waiting: &[],
                junk_label: None,
            };
            let back = super::take_back(&snapshot, &acted.undo, now()).unwrap();
            let mut told = told(&back);
            told.sort();
            let mut want = want;
            want.sort();
            assert_eq!(told, want);
        }
    }

    #[test]
    fn a_deletion_is_addressed_before_it_is_written_and_everything_else_after() {
        let view = within(view(1), MailboxRole::Trash);
        let accounts = Accounts::fixture([Account::new(
            account(),
            "me@example.test",
            plan(imap()),
            Some(folders()),
        )]);
        let destroyed = decide(&accounts, &view, &[], Op::Destroy).unwrap();
        assert_eq!(destroyed.commit.queue[0].resolve, Resolve::BeforeForward);
        let read = decide(&accounts, &view, &[], Op::SetRead(ReadState::Read)).unwrap();
        assert_eq!(read.commit.queue[0].resolve, Resolve::AfterForward);
        // Work that names nothing the server holds is made here alone, for a person's act and a
        // rule's alike.
        assert!(
            read.commit
                .queue
                .iter()
                .all(|queue| queue.unplaced == Unplaced::Skip)
        );
    }

    #[test]
    fn spam_teaches_the_filter_from_the_messages_as_they_were() {
        let spammy = within(view(1), MailboxRole::Spam);
        let archived = within(view(4), MailboxRole::Archive);
        let accounts = accounts_with_server();
        let junk = LabelId::generate();
        let mut marked = view(2);
        marked.messages[0].labels = vec![junk];
        let views = [view(3), spammy, marked, archived];
        let labels = [label(junk, crate::junk::JUNK_LABEL)];
        let taught = |op: Op, of: usize| {
            decide(&accounts, &views[of], &labels, op)
                .unwrap()
                .commit
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::JunkTaught { judged, words, .. } => Some((*judged, words.clone())),
                    Row::JunkSender { .. } => None,
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        let words = crate::junk::words(&views[0].messages[0]);
        assert_eq!(taught(Op::Spam, 0), [(Judged::Spam, words)]);
        // Not Spam teaches only about what was in Spam.
        assert_eq!(taught(Op::Restore, 3), []);
        assert_eq!(taught(Op::Restore, 1).len(), 1);
        assert_eq!(taught(Op::Restore, 1)[0].0, Judged::Ham);
        // Taking the junk label off teaches Not Spam about what carried it; putting it on
        // teaches nothing.
        assert_eq!(
            taught(Op::Label(junk, Membership::Out), 2)[0].0,
            Judged::Ham
        );
        assert_eq!(taught(Op::Label(junk, Membership::In), 0), []);
        assert_eq!(taught(Op::Archive, 0), []);
    }

    #[test]
    fn spam_and_not_spam_say_it_of_the_sender_unless_the_sender_is_oneself() {
        let accounts = accounts_with_server();
        let said = |view: &ThreadView, op: Op| {
            decide(&accounts, view, &[], op)
                .unwrap()
                .commit
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::JunkSender { message, judged } => Some((*message, *judged)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let theirs = within(view(1), MailboxRole::Spam);
        let id = theirs.messages[0].id;
        assert_eq!(said(&theirs, Op::Restore), [(id, Judged::Ham)]);
        assert_eq!(said(&view(1), Op::Spam), [(id, Judged::Spam)]);
        let mut mine = within(view(2), MailboxRole::Spam);
        mine.messages[0].from = Some(mail_domain::Address::new(
            "me@example.test".parse().unwrap(),
        ));
        assert_eq!(said(&mine, Op::Restore), []);
    }

    // -- taking back --------------------------------------------------------------------

    fn waiting_for(acted: &Acted, id: i64, tried: u32, named: bool) -> Waiting {
        Waiting {
            id: OutboxId::from_i64(id),
            op: match acted.undo.remote.as_ref().unwrap() {
                RemoteIntent::File { .. } => ProtoOp::File {
                    remotes: Vec::new(),
                    folder: "Projects".to_owned(),
                },
                RemoteIntent::Copy { .. } => ProtoOp::Copy {
                    remotes: Vec::new(),
                    folder: "Projects".to_owned(),
                },
                _ => ProtoOp::Destroy {
                    remotes: Vec::new(),
                },
            },
            undo: acted.undo.inverse.clone(),
            forward: named.then_some(acted.undo.forward.id),
            attempts: tried,
        }
    }

    fn accounts_with_server() -> Accounts {
        Accounts::fixture([Account::new(
            account(),
            "me@example.test",
            plan(imap()),
            Some(folders()),
        )])
    }

    fn taken(accounts: &Accounts, waiting: &[Waiting], entry: &Undo) -> Result<Commit, Refused> {
        take_back(
            &TakeBackSnapshot {
                accounts,
                waiting,
                junk_label: None,
            },
            entry,
            now(),
        )
    }

    #[test]
    fn taking_back_a_move_to_the_trash_puts_the_labels_on_again() {
        let kept = LabelId::generate();
        let caps = AccountCaps {
            labels: ServerLabels::Supported,
            ..folders()
        };
        let accounts = Accounts::fixture([Account::new(
            account(),
            "me@example.test",
            plan(imap()),
            Some(caps),
        )]);
        let mut view = view(1);
        view.messages[0].labels = vec![kept];
        let id = view.messages[0].id;
        let trashed = decide(&accounts, &view, &[folder(kept, "Receipts")], Op::Trash)
            .expect("the inbox offers the trash");
        let back = taken(&accounts, &[], &trashed.undo).expect("a move can be taken back");
        let queued: Vec<&RemoteIntent> = back.queue.iter().map(|queue| &queue.intent).collect();
        assert_eq!(
            queued,
            [
                &RemoteIntent::SetMailbox {
                    messages: vec![id],
                    role: MailboxRole::Inbox,
                },
                &RemoteIntent::SetLabels {
                    messages: vec![id],
                    add: vec![kept],
                    remove: Vec::new(),
                },
            ]
        );
    }

    #[test]
    fn a_move_not_yet_sent_is_withdrawn_with_its_undo_and_a_sent_one_is_not() {
        let accounts = accounts_with_server();
        let filed = LabelId::generate();
        let view = view(1);
        let moved = decide(
            &accounts,
            &view,
            &[folder(filed, "Projects")],
            Op::File(filed),
        )
        .unwrap();
        let entry = &moved.undo;
        // Waiting, named or queued before acts were: withdrawn.
        for named in [true, false] {
            let waiting = [waiting_for(&moved, 1, 0, named)];
            let commit = taken(&accounts, &waiting, entry).unwrap();
            assert_eq!(commit.forward, entry.inverse);
            assert_eq!(
                commit.rows,
                [Row::Withdrawn {
                    forward: entry.forward.id,
                    inverse: entry.inverse.clone()
                }],
                "named: {named}"
            );
        }
        // Tried, or gone: taken back here, and the server keeps it filed.
        for waiting in [vec![waiting_for(&moved, 1, 1, true)], vec![]] {
            let commit = taken(&accounts, &waiting, entry).unwrap();
            assert!(commit.rows.is_empty());
            // A filing has no reverse to tell the server.
            assert!(commit.queue.is_empty());
        }
        // Another act's entry is not this one's.
        let other = decide(
            &accounts,
            &view,
            &[folder(filed, "Projects")],
            Op::File(filed),
        )
        .unwrap();
        let waiting = [waiting_for(&other, 1, 0, true)];
        assert!(taken(&accounts, &waiting, entry).unwrap().rows.is_empty());
    }

    #[test]
    fn a_move_stays_queued_under_a_later_entry_that_acts_on_the_same_message() {
        let accounts = accounts_with_server();
        let filed = LabelId::generate();
        let view = view(1);
        let moved = decide(
            &accounts,
            &view,
            &[folder(filed, "Projects")],
            Op::File(filed),
        )
        .unwrap();
        let read = decide(&accounts, &view, &[], Op::SetRead(ReadState::Read)).unwrap();
        let mut later = waiting_for(&read, 2, 0, true);
        later.op = ProtoOp::SetFlags {
            remotes: Vec::new(),
            read: Some(ReadState::Read),
            star: None,
        };
        let waiting = [waiting_for(&moved, 1, 0, true), later.clone()];
        // The later entry's undo names the same message.
        assert!(
            taken(&accounts, &waiting, &moved.undo)
                .unwrap()
                .rows
                .is_empty()
        );
        // One that touches nothing of it does not hold it.
        later.undo = Patch {
            id: later.undo.id,
            changes: vec![Change::MessageStar(MessageId::generate(), Star::Starred)],
        };
        let waiting = [waiting_for(&moved, 1, 0, true), later];
        assert_eq!(
            taken(&accounts, &waiting, &moved.undo).unwrap().rows.len(),
            1
        );
    }

    #[test]
    fn a_copy_the_server_has_made_cannot_be_taken_back() {
        let accounts = accounts_with_server();
        let view = view(1);
        let filed = LabelId::generate();
        let copied = decide(
            &accounts,
            &view,
            &[folder(filed, "Projects")],
            Op::Copy(filed),
        )
        .unwrap();
        assert!(taken(&accounts, &[], &copied.undo).is_err());
        let waiting = [waiting_for(&copied, 1, 0, true)];
        assert_eq!(
            taken(&accounts, &waiting, &copied.undo).unwrap().rows.len(),
            1
        );
    }

    #[test]
    fn what_the_server_was_told_is_told_back_and_a_send_is_not_ours_to_take_back() {
        let accounts = accounts_with_server();
        let view = view(1);
        let read = decide(&accounts, &view, &[], Op::SetRead(ReadState::Read)).unwrap();
        let commit = taken(&accounts, &[], &read.undo).unwrap();
        assert_eq!(commit.queue.len(), 1);
        assert_eq!(commit.queue[0].undo, read.undo.forward);
        assert_eq!(commit.queue[0].resolve, Resolve::AfterForward);
        let local = Accounts::fixture([Account::new(
            account(),
            "me@example.test",
            plan(Incoming::Local),
            None,
        )]);
        assert!(taken(&local, &[], &read.undo).unwrap().queue.is_empty());
        let mut resent = read.undo.clone();
        resent.resend = Some(crate::undo::Resend {
            draft: mail_domain::DraftId::generate(),
            at: now(),
            pictures: crate::picture::PictureSize::ALL[0],
        });
        assert!(taken(&accounts, &[], &resent).is_err());
    }

    #[test]
    fn taking_back_spam_or_not_spam_takes_back_what_it_taught() {
        let accounts = accounts_with_server();
        let view = view(1);
        let spam = decide(&accounts, &view, &[], Op::Spam).unwrap();
        let commit = taken(&accounts, &[], &spam.undo).unwrap();
        assert!(matches!(
            &commit.rows[..],
            [Row::JunkForgotten {
                judged: Judged::Spam,
                ..
            }]
        ));
    }
}
