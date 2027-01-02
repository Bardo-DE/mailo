//! How an attempt ends: the entry goes, is tried again, is parked for the person, or is given up
//! and its undo put back; and taking an act's entry back before the server was tried.

use std::collections::{BTreeMap, HashMap};

use jiff::Timestamp;
use mail_domain::{
    Change, FollowUp, Hue, LabelId, MailboxRole, Membership, MessageId, OutboxId, Patch, ProtoOp,
    ReadState, ReplyMark, Retry, Star, ThreadId, UndoId,
};

use super::{Entry, get, touch};
use crate::codec::{self, from_json};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, draft, folder, label, message, not_done, thread};

const DELETE: &str = include_str!("../../sql/outbox/delete.sql");
const RETRY: &str = include_str!("../../sql/outbox/retry.sql");
const PARK: &str = include_str!("../../sql/outbox/park.sql");
const UNDO_GET: &str = include_str!("../../sql/outbox/undo_get.sql");
const WITHDRAWABLE: &str = include_str!("../../sql/outbox/withdrawable.sql");
const SUPERSEDED: &str = include_str!("../../sql/outbox/superseded.sql");

/// How a queued operation finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settle {
    /// The server did it.
    Ok,
    /// The server did not; [`Retry`] says what to do about it.
    Failed { reason: String, retry: Retry },
    /// Refused for good after the server had done it for some of its messages: those of `done`
    /// keep what was done to them, and the rest of the undo is put back.
    InPart {
        reason: String,
        done: Vec<MessageId>,
    },
}

/// What settling did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settled {
    /// There was no such entry: another settled it, took its place, or went with its draft while
    /// it ran. Nothing to settle.
    Gone,
    /// A later entry had taken its place, so this one was dropped whatever its outcome.
    Superseded,
    /// The server did it and the entry is gone. Its operation is returned for what a confirmation
    /// also does (teaching the contact book of a submission, letting go of a deleted folder).
    Done(ProtoOp),
    /// Tried again at this time.
    Retrying { at: Timestamp },
    /// Left queued until this time, for the person to sign in or allow Mail again.
    Parked { until: Timestamp },
    /// Refused for good: the entry is gone and its undo put back.
    Undone(Undone),
}

/// What putting an undo back left to the caller.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Undone {
    /// The changes of the undo that restore a whole message or draft, which the caller puts back
    /// from the blobs the entry kept, the message and draft records being its to build.
    pub left: Vec<Change>,
}

/// Records how an attempt of an entry ended. A failure that can be retried waits the backoff
/// (`mail_logic::outbox::retry_wait`), one that waits on the person is parked for a day, and one
/// that is refused for good drops the entry and puts back its undo, except where the server did
/// it already, and keeps that it did not happen ([`crate::not_done`]). [`StoreError::Unreadable`] when the undo of an entry given up cannot be read: the
/// entry stays.
pub async fn settle(
    write: &mut Write,
    id: OutboxId,
    settle: Settle,
    now: Timestamp,
) -> Result<Settled, StoreError> {
    let Some(entry) = get(write, id).await? else {
        return Ok(Settled::Gone);
    };
    if entry.superseded {
        remove(write, id).await?;
        return Ok(Settled::Superseded);
    }
    match settle {
        Settle::Ok => {
            remove(write, id).await?;
            Ok(Settled::Done(entry.op))
        }
        Settle::Failed { reason, retry } => match retry {
            Retry::Now | Retry::After(_) => retrying(write, &entry, &retry, &reason, now).await,
            Retry::NeedsReauth | Retry::NeedsGrant => parked(write, &entry, &reason, now).await,
            Retry::Fatal | Retry::Unanswered => {
                not_done::keep(write, &entry, &reason, now).await?;
                Ok(Settled::Undone(give_up(write, id, &[], now).await?))
            }
        },
        Settle::InPart { reason, done } => {
            not_done::keep(write, &entry, &reason, now).await?;
            Ok(Settled::Undone(give_up(write, id, &done, now).await?))
        }
    }
}

/// Takes back the entry an act queued, if the server has not been tried with it: dropped, with
/// its undo put back. `None` when there is no such entry, or it has been tried.
/// [`StoreError::Unreadable`] when its undo cannot be read, and nothing is changed.
pub async fn withdraw(
    write: &mut Write,
    forward: UndoId,
    now: Timestamp,
) -> Result<Option<Undone>, StoreError> {
    let found: Option<i64> = sqlx::query_scalar(WITHDRAWABLE)
        .bind(codec::id_blob(forward.as_uuid()))
        .fetch_optional(write.connection())
        .await?;
    match found {
        Some(id) => Ok(Some(
            give_up(write, OutboxId::from_i64(id), &[], now).await?,
        )),
        None => Ok(None),
    }
}

/// The entries of `account` that another has taken the place of, oldest first.
pub async fn superseded(
    reads: &mut impl Reads,
    account: &mail_domain::AccountId,
) -> Result<Vec<OutboxId>, StoreError> {
    let rows = sqlx::query_scalar::<_, i64>(SUPERSEDED)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    Ok(rows.into_iter().map(OutboxId::from_i64).collect())
}

/// Drops the superseded entries of `account` except `running`, those a drain has under way, which
/// settle themselves when they end. How many were dropped.
pub async fn drop_superseded(
    write: &mut Write,
    account: &mail_domain::AccountId,
    running: &[OutboxId],
) -> Result<usize, StoreError> {
    let mut dropped = 0;
    for id in superseded(write, account).await? {
        if !running.contains(&id) {
            sqlx::query(DELETE)
                .bind(id.as_i64())
                .execute(write.connection())
                .await?;
            dropped += 1;
        }
    }
    if dropped > 0 {
        write.touch(Areas::OUTBOX);
    }
    Ok(dropped)
}

async fn retrying(
    write: &mut Write,
    entry: &Entry,
    retry: &Retry,
    reason: &str,
    now: Timestamp,
) -> Result<Settled, StoreError> {
    let wait = mail_logic::outbox::retry_wait(retry, entry.attempts);
    // A wait past the last instant there is is the last instant: never.
    let at = now.checked_add(wait).unwrap_or(Timestamp::MAX);
    sqlx::query(RETRY)
        .bind(codec::millis(at))
        .bind(reason)
        .bind(entry.id.as_i64())
        .execute(write.connection())
        .await?;
    write.touch(Areas::OUTBOX);
    Ok(Settled::Retrying { at })
}

async fn parked(
    write: &mut Write,
    entry: &Entry,
    reason: &str,
    now: Timestamp,
) -> Result<Settled, StoreError> {
    // A wait past the last instant there is is the last instant: never.
    let until = now
        .checked_add(mail_logic::outbox::park())
        .unwrap_or(Timestamp::MAX);
    sqlx::query(PARK)
        .bind(codec::millis(until))
        .bind(reason)
        .bind(entry.id.as_i64())
        .execute(write.connection())
        .await?;
    write.touch(Areas::OUTBOX);
    Ok(Settled::Parked { until })
}

/// Drops an entry, with its messages, blobs and pending changes, and says its threads changed.
async fn remove(write: &mut Write, id: OutboxId) -> Result<(), StoreError> {
    touch(write, id.as_i64()).await?;
    sqlx::query(DELETE)
        .bind(id.as_i64())
        .execute(write.connection())
        .await?;
    Ok(())
}

/// The patch that would put back the act which queued entry `id`; `None` when there is no such
/// entry. Read apart from the entry itself, so an undo that cannot be read stops only what needs it.
pub async fn undo_of(reads: &mut impl Reads, id: OutboxId) -> Result<Option<Patch>, StoreError> {
    let text: Option<String> = sqlx::query_scalar(UNDO_GET)
        .bind(id.as_i64())
        .fetch_optional(reads.connection())
        .await?;
    text.map(|text| from_json("outbox undo", &text)).transpose()
}

/// Drops an entry the server will not do and puts back its undo, except the changes about `done`.
/// The undo is read first, so one that cannot be read changes nothing.
async fn give_up(
    write: &mut Write,
    id: OutboxId,
    done: &[MessageId],
    now: Timestamp,
) -> Result<Undone, StoreError> {
    let Some(patch) = undo_of(write, id).await? else {
        return Ok(Undone::default());
    };
    crate::remote::refused(write, id).await?;
    remove(write, id).await?;
    let changes = patch
        .changes
        .into_iter()
        .filter(|change| message_of(change).is_none_or(|message| !done.contains(&message)))
        .collect();
    put_back(write, changes, now).await
}

/// The message a change is about, for a change about one message.
fn message_of(change: &Change) -> Option<MessageId> {
    match change {
        Change::MessageRead(message, _)
        | Change::MessageStar(message, _)
        | Change::MessageFlag(message, _)
        | Change::MessageMark(message, _, _)
        | Change::MessageMailbox(message, _)
        | Change::MessageLabel(message, _, _)
        | Change::MessageReport(message, _)
        | Change::MessageDelete(message) => Some(*message),
        Change::MessageUpsert(message) => Some(message.id),
        Change::ThreadSnooze(..)
        | Change::ThreadPin(..)
        | Change::ThreadMute(..)
        | Change::ThreadFollowUp(..)
        | Change::LabelUpsert(_)
        | Change::DraftUpsert(_)
        | Change::DraftDelete(_)
        | Change::LabelRemove(_)
        | Change::FolderUpsert(_)
        | Change::FolderRemove(_)
        | Change::FolderRename { .. } => None,
    }
}

/// Applies the changes of an undo. Each kind of change on messages is one call, so a thread is
/// recomputed once per kind however many of its messages the undo touches, not once per change.
/// A change to something gone since (a message, a thread, a label) has nothing to put back and is
/// passed over; one that restores a whole message or draft is handed back.
async fn put_back(
    write: &mut Write,
    changes: Vec<Change>,
    now: Timestamp,
) -> Result<Undone, StoreError> {
    let mut left = Vec::new();
    let mut reads: BTreeMap<MessageId, ReadState> = BTreeMap::new();
    let mut stars: BTreeMap<MessageId, Star> = BTreeMap::new();
    let mut flags: Vec<(MessageId, Hue)> = Vec::new();
    let mut marks: Vec<(MessageId, ReplyMark, Membership)> = Vec::new();
    let mut roles: BTreeMap<MessageId, MailboxRole> = BTreeMap::new();
    let mut labels: Vec<(MessageId, LabelId, Membership)> = Vec::new();
    let mut label_upserts = Vec::new();
    let mut label_removes = Vec::new();
    let mut folders = Vec::new();
    let mut threads = Vec::new();
    let mut deletes = Vec::new();
    let mut reports = Vec::new();
    let mut draft_deletes = Vec::new();
    for change in changes {
        match change {
            Change::MessageRead(id, state) => {
                reads.insert(id, state);
            }
            Change::MessageStar(id, state) => {
                stars.insert(id, state);
            }
            Change::MessageFlag(id, hue) => flags.push((id, hue)),
            Change::MessageMark(id, mark, membership) => marks.push((id, mark, membership)),
            Change::MessageMailbox(id, role) => {
                roles.insert(id, role);
            }
            Change::MessageLabel(id, label, membership) => labels.push((id, label, membership)),
            Change::MessageDelete(id) => deletes.push(id),
            Change::MessageReport(id, report) => reports.push((id, report)),
            Change::LabelUpsert(label) => label_upserts.push(label),
            Change::LabelRemove(id) => label_removes.push(id),
            Change::DraftDelete(id) => draft_deletes.push(id),
            Change::FolderUpsert(_) | Change::FolderRemove(_) | Change::FolderRename { .. } => {
                folders.push(change);
            }
            Change::ThreadSnooze(..)
            | Change::ThreadPin(..)
            | Change::ThreadMute(..)
            | Change::ThreadFollowUp(..) => threads.push(change),
            Change::MessageUpsert(_) | Change::DraftUpsert(_) => left.push(change),
        }
    }
    for upsert in label_upserts {
        if label::get(write, upsert.id).await?.is_none() {
            label::insert(write, &upsert).await?;
        }
    }
    for change in folders {
        put_back_folder(write, change).await?;
    }
    put_back_messages(write, reads, stars, flags, roles, labels, now).await?;
    message::set_reply_marks(write, &marks).await?;
    for change in threads {
        put_back_thread(write, change).await?;
    }
    // A message gone since keeps nothing: `set_report` writes only for one that is held.
    for (id, report) in reports {
        message::set_report(write, id, report).await?;
    }
    if !deletes.is_empty() {
        message::delete(write, &deletes).await?;
    }
    for id in draft_deletes {
        draft::remove(write, id).await?;
    }
    for id in label_removes {
        label::remove(write, id).await?;
    }
    Ok(Undone { left })
}

async fn put_back_messages(
    write: &mut Write,
    reads: BTreeMap<MessageId, ReadState>,
    stars: BTreeMap<MessageId, Star>,
    flags: Vec<(MessageId, Hue)>,
    roles: BTreeMap<MessageId, MailboxRole>,
    labels: Vec<(MessageId, LabelId, Membership)>,
    now: Timestamp,
) -> Result<(), StoreError> {
    for state in [ReadState::Read, ReadState::Unread] {
        let ids: Vec<MessageId> = reads
            .iter()
            .filter(|(_, wanted)| **wanted == state)
            .map(|(id, _)| *id)
            .collect();
        if !ids.is_empty() {
            message::set_read(write, &ids, state).await?;
        }
    }
    for state in [Star::Starred, Star::Unstarred] {
        let ids: Vec<MessageId> = stars
            .iter()
            .filter(|(_, wanted)| **wanted == state)
            .map(|(id, _)| *id)
            .collect();
        if !ids.is_empty() {
            message::set_star(write, &ids, state).await?;
        }
    }
    if !flags.is_empty() {
        message::set_flag(write, &flags).await?;
    }
    let mut by_role: BTreeMap<MailboxRole, Vec<MessageId>> = BTreeMap::new();
    for (id, role) in roles {
        by_role.entry(role).or_default().push(id);
    }
    for (role, ids) in by_role {
        message::set_role(write, &ids, role, now).await?;
    }
    // A label or a message gone since has nothing to put back, and the write would be refused.
    let mut held_messages: HashMap<MessageId, bool> = HashMap::new();
    let mut held_labels: HashMap<LabelId, bool> = HashMap::new();
    let mut kept = Vec::with_capacity(labels.len());
    for (id, label_id, membership) in labels {
        if !held(write, &mut held_messages, id).await? {
            continue;
        }
        let known = match held_labels.get(&label_id) {
            Some(known) => *known,
            None => {
                let known = label::get(write, label_id).await?.is_some();
                held_labels.insert(label_id, known);
                known
            }
        };
        if known {
            kept.push((id, label_id, membership));
        }
    }
    if !kept.is_empty() {
        message::change_labels(write, &kept).await?;
    }
    Ok(())
}

async fn held(
    write: &mut Write,
    known: &mut HashMap<MessageId, bool>,
    id: MessageId,
) -> Result<bool, StoreError> {
    if let Some(held) = known.get(&id) {
        return Ok(*held);
    }
    let held = message::thread_of(write, id).await?.is_some();
    known.insert(id, held);
    Ok(held)
}

async fn put_back_thread(write: &mut Write, change: Change) -> Result<(), StoreError> {
    let done = match change {
        Change::ThreadSnooze(id, snooze) => thread::set_snooze(write, id, snooze).await,
        Change::ThreadPin(id, pin) => thread::set_pin(write, id, pin).await,
        Change::ThreadMute(id, mute) => thread::set_mute(write, id, mute).await,
        // Of what the server is told, archiving ends a reminder that came back, and its undo
        // brings that one back: either is taken back, and one the person set since is kept.
        Change::ThreadFollowUp(id, before) => match (before, held_reminder(write, id).await?) {
            (FollowUp::Inactive, Some(FollowUp::Returned { .. }))
            | (FollowUp::Until { .. } | FollowUp::Returned { .. }, Some(FollowUp::Inactive)) => {
                thread::set_follow_up(write, id, before).await
            }
            _ => Ok(()),
        },
        _ => Ok(()),
    };
    passed_over(done)
}

/// The reminder the conversation has now; `None` when it is gone.
async fn held_reminder(
    reads: &mut impl Reads,
    id: ThreadId,
) -> Result<Option<FollowUp>, StoreError> {
    Ok(thread::get(reads, id).await?.map(|row| row.follow_up))
}

async fn put_back_folder(write: &mut Write, change: Change) -> Result<(), StoreError> {
    let done = match change {
        Change::FolderUpsert(listed) => folder::put(write, &listed.account, &listed).await,
        Change::FolderRemove(mailbox) => folder::remove(write, &mailbox.account, &mailbox.path)
            .await
            .map(|_| ()),
        Change::FolderRename {
            from,
            to,
            delimiter,
        } => folder::rename(write, &from.account, &from.path, &to, delimiter).await,
        _ => Ok(()),
    };
    passed_over(done)
}

/// A change to something that is gone has nothing to put back; any other failure is the call's.
fn passed_over(done: Result<(), StoreError>) -> Result<(), StoreError> {
    match done {
        Err(StoreError::NotFound { .. }) => Ok(()),
        other => other,
    }
}
