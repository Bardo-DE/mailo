//! What happens to a conversation when it is archived, starred, labelled, snoozed or moved, and
//! how that is taken back.
//!
//! One operation is applied locally and, when the account has a server, queued for it; what it
//! returns is the [`Undo`] that reverses both. A conversation is archived the same way whoever
//! asks: the same patch, the same queued work for the server, the same undo.

use crate::error::CoreError;
use crate::write::CommitError;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::act::{Act, ActSnapshot, Acted, Refused, TakeBackSnapshot, Waiting, junk_label};
use mail_logic::erase::Delete;
use mail_logic::undo::Undo;
use mail_store::{Reads, Store, StoreError, Write};

/// What a refused commit leaves of it for the caller's transaction: the store's own error, or, for
/// a commit that names nothing the server holds or was decided over what has changed, a refusal
/// that makes the caller drop its transaction rather than commit what was written before it.
pub(crate) fn refused(error: CommitError) -> StoreError {
    match error {
        CommitError::Store(error) => error,
        other => StoreError::Conflict {
            why: other.to_string(),
        },
    }
}

/// Take back one operation: its inverse, written like any other patch, and the reverse queued
/// for the server when the operation had told it anything.
///
/// Refused when it cannot be taken back, and then nothing changed: a reverse the server cannot be
/// told is not taken back here either, or the two would disagree until the next sync put the
/// operation back without a word.
///
/// Decided over what is waiting in the outbox ([`mail_logic::act::take_back`]) and written whole:
/// the inverse, the reverse, and a move or copy not yet sent taken out of the outbox by the name
/// of the act that queued it.
///
/// Nothing marks an entry as taken by a pass that is running, so there is a window this does not
/// close for a move a sync is already sending, the window's own or `mailo watch`'s: it still
/// reaches the server, and its confirmation then settles an entry that is no longer here. The
/// message is back here and filed there, and the next sync shows it filed.
pub async fn take_back(store: &Store, entry: &Undo) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    take_back_in(&mut write, entry).await?;
    write.commit().await?;
    Ok(())
}

/// [`take_back`], in the transaction the caller holds. The caller commits it, or drops it to write
/// nothing. One refused has written nothing, so the rest of the transaction can go on.
pub async fn take_back_in(write: &mut Write, entry: &Undo) -> Result<(), CoreError> {
    let entry = &keeping_reminder(write, entry).await?;
    let accounts = crate::gather::acting_accounts(write).await?;
    // The whole queue, not only what is due: a later operation waiting out a retry or a
    // credential is later all the same.
    // Read only where it decides something: with a thousand conversations archived at once, each
    // undo reading all of it would take as long as the square of that.
    let queue = if mail_logic::act::reads_queue(entry) {
        mail_store::outbox::due(write, &entry.account, queue_horizon()).await?
    } else {
        Vec::new()
    };
    let mut waiting: Vec<Waiting> = Vec::with_capacity(queue.len());
    for queued in queue {
        // An entry gone since the queue was listed is no longer waiting.
        let Some(undo) = mail_store::outbox::undo_of(write, queued.id).await? else {
            continue;
        };
        waiting.push(Waiting {
            id: queued.id,
            op: queued.op,
            undo,
            forward: queued.forward,
            attempts: queued.attempts,
        });
    }
    let snapshot = TakeBackSnapshot {
        accounts: &accounts,
        waiting: &waiting,
        junk_label: junk_label(&mail_store::label::list(write, &entry.account).await?),
    };
    let commit = mail_logic::act::take_back(&snapshot, entry, Timestamp::now())?;
    crate::write::commit(write, &commit)
        .await
        .map_err(refused)?;
    // A draft put back is one written: its copy on the server went with it, and comes back too.
    for change in &entry.inverse.changes {
        if let Change::DraftUpsert(draft) = change {
            crate::compose::follow_on_server(write, draft, Timestamp::now()).await?;
        }
    }
    Ok(())
}

/// `entry` without the reminder it would put back, where another was set since it ended one:
/// archiving ends one that came back ([`Op::Archive`]), and the person's next is not to be lost to
/// taking that back, nor to the server refusing to have it taken back, which puts `forward` back.
async fn keeping_reminder(reads: &mut impl Reads, entry: &Undo) -> Result<Undo, StoreError> {
    let mut entry = entry.clone();
    let ended = entry
        .forward
        .changes
        .iter()
        .find_map(|change| match change {
            Change::ThreadFollowUp(thread, FollowUp::Inactive) => Some(*thread),
            _ => None,
        });
    if let Some(thread) = ended
        && let Some(held) = crate::read::summary(reads, thread).await?
        && held.follow_up != FollowUp::Inactive
    {
        let reminder = |change: &Change| matches!(change, Change::ThreadFollowUp(..));
        entry.inverse.changes.retain(|change| !reminder(change));
        entry.forward.changes.retain(|change| !reminder(change));
    }
    Ok(entry)
}

/// A moment after every queued entry's next attempt, so that `outbox::due` lists the whole queue.
///
/// `Timestamp::MAX` is in year 9999 (four digits), so as the fixed-width text the store compares
/// it still sorts after every real time.
fn queue_horizon() -> Timestamp {
    Timestamp::MAX
}

/// What the server was last seen to support, or, before the first sync, nothing: a change is
/// then made here alone and the server hears nothing, rather than hearing a guess.
pub async fn caps_here(
    reads: &mut impl Reads,
    account: &AccountId,
    now: Timestamp,
) -> Result<AccountCaps, StoreError> {
    Ok(mail_store::account::caps(reads, account)
        .await?
        .unwrap_or_else(|| mail_logic::act::local_caps(now)))
}

/// Apply one resolved operation the person asked for to a conversation, or to one message of it:
/// locally, and to the server when it has a server half. `delete` is what they chose Delete to mean:
/// what [`Op::Trash`] moves is marked with the move to be erased once the server holds it
/// ([`crate::erase::mark_deleted`]) when that is at once.
///
/// Returns what it takes to undo it, which the caller keeps to take it back, or why it was refused
/// ([`Refused`]).
pub async fn perform(
    store: &Store,
    on: On,
    op: Op,
    delete: Delete,
    now: Timestamp,
) -> Result<Undo, CoreError> {
    let erased = op == Op::Trash && delete == Delete::Now;
    let mut write = store.write().await?;
    let undo = perform_in(&mut write, on, op, now).await?;
    if erased {
        crate::erase::mark_deleted(&mut write, std::slice::from_ref(&undo), now).await?;
    }
    write.commit().await?;
    Ok(undo)
}

/// What [`perform`] does before what the person chose comes into it, in the transaction the caller
/// holds. The caller commits it, or drops it to write nothing.
///
/// The conversation is read, the operation decided ([`mail_logic::act::act`]) and written in one
/// go, so a message that arrives meanwhile is not missed. The server's half is queued with it:
/// an operation the server cannot be told is not done here either, and nothing is left half
/// written, as a folder that cannot be queued is not made (`folder::apply`). That refusal is a
/// [`StoreError::Conflict`], and the caller drops the transaction on it.
pub async fn perform_in(
    write: &mut Write,
    on: On,
    op: Op,
    now: Timestamp,
) -> Result<Undo, CoreError> {
    Ok(done(write, on.thread(), on.target(), op, now).await?.undo)
}

/// Decide one operation on `thread` over the store as it stands in the caller's transaction, and
/// write it there.
async fn done(
    write: &mut Write,
    thread: ThreadId,
    target: Target,
    op: Op,
    now: Timestamp,
) -> Result<Acted, CoreError> {
    let accounts = crate::gather::acting_accounts(write).await?;
    let view = crate::gather::thread_view(write, thread)
        .await?
        .ok_or(Refused::Gone)?;
    let labels = mail_store::label::list(write, &view.thread.summary.account).await?;
    let snapshot = ActSnapshot {
        view: &view,
        accounts: &accounts,
        labels: &labels,
    };
    let acted = mail_logic::act::act(&snapshot, &Act { target, op }, now)?;
    crate::write::commit(write, &acted.commit)
        .await
        .map_err(refused)?;
    Ok(acted)
}

/// Delete forever what `on` holds in Trash or Spam, here and on the server. Returns the
/// messages it removed; refused when there are none.
///
/// The deletion is queued while the store still knows where each message is, and the messages
/// removed in the same commit (`Resolve::BeforeForward`); nothing is returned to undo it.
pub async fn destroy(write: &mut Write, on: On) -> Result<Vec<MessageId>, CoreError> {
    destroy_target(write, on.thread(), on.target()).await
}

/// [`destroy`], for `messages` of `thread` alone: those of them in Trash or Spam are deleted
/// forever, and the rest of the conversation stays. What erasing Trash and Spam by themselves
/// uses ([`crate::erase`]), which picks messages by how long each has been there.
pub async fn destroy_messages(
    write: &mut Write,
    thread: ThreadId,
    messages: Vec<MessageId>,
) -> Result<Vec<MessageId>, CoreError> {
    destroy_target(write, thread, Target::Messages(messages)).await
}

/// [`destroy`] and [`destroy_messages`]: Delete forever on `target` within `thread`.
async fn destroy_target(
    write: &mut Write,
    thread: ThreadId,
    target: Target,
) -> Result<Vec<MessageId>, CoreError> {
    let acted = done(write, thread, target, Op::Destroy, Timestamp::now()).await?;
    Ok(acted
        .commit
        .forward
        .changes
        .iter()
        .filter_map(|change| match change {
            Change::MessageDelete(m) => Some(*m),
            _ => None,
        })
        .collect())
}

#[cfg(test)]
mod tests;
