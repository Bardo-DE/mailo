//! What happens to a conversation when it is archived, starred, labelled, snoozed or moved, and
//! how that is taken back.
//!
//! One operation is applied locally and, when the account has a server, queued for it; what it
//! returns is the [`Undo`] that reverses both. A conversation is archived the same way whoever
//! asks: the same patch, the same queued work for the server, the same undo.

use crate::error::Logged;
use crate::write::CommitError;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Accounts;
use mail_logic::act::{Act, ActSnapshot, TakeBackSnapshot, Waiting};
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
/// `false` when it could not be taken back, and then nothing changed: a reverse the server
/// cannot be told is not taken back here either, or the two would disagree until the next sync
/// put the operation back without a word.
///
/// Decided over what is waiting in the outbox ([`mail_logic::act::take_back`]) and written whole:
/// the inverse, the reverse, and a move or copy not yet sent taken out of the outbox by the name
/// of the act that queued it.
///
/// Nothing marks an entry as taken by a pass that is running, so there is a window this does not
/// close for a move a sync is already sending, the window's own or `mailo watch`'s: it still
/// reaches the server, and its confirmation then settles an entry that is no longer here. The
/// message is back here and filed there, and the next sync shows it filed.
pub async fn take_back(store: &Store, entry: &Undo) -> bool {
    let accounts = crate::gather::acting_accounts_of(store).await;
    let taken = async {
        let mut write = store.write().await?;
        let taken = take_back_with(&mut write, &accounts, entry).await?;
        write.commit().await?;
        Ok::<_, StoreError>(taken)
    };
    taken
        .await
        .or_log("an undo could not be applied")
        // an undo that could not be written (said above) is not taken back
        .unwrap_or_default()
}

/// [`take_back`], over accounts already read, in the transaction the caller holds. The caller
/// commits it, or drops it to write nothing.
pub async fn take_back_with(
    write: &mut Write,
    accounts: &Accounts,
    entry: &Undo,
) -> Result<bool, StoreError> {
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
        accounts,
        waiting: &waiting,
        junk_label: crate::gather::junk_label(write, &entry.account).await?,
    };
    let Some(commit) = mail_logic::act::take_back(&snapshot, entry, Timestamp::now()) else {
        return Ok(false);
    };
    crate::write::commit(write, &commit)
        .await
        .map_err(refused)?;
    Ok(true)
}

/// A moment after every queued entry's next attempt, so that `outbox::due` lists the whole queue.
///
/// `Timestamp::MAX` is in year 9999 (four digits), so as the fixed-width text the store compares
/// it still sorts after every real time.
fn queue_horizon() -> Timestamp {
    Timestamp::MAX
}

/// What the server was last seen to support, or, before the first sync, nothing: a change is
/// then made here alone and the server hears nothing, rather than hearing a guess. A
/// capability that cannot be read is the same.
pub async fn caps_here(reads: &mut impl Reads, account: &AccountId, now: Timestamp) -> AccountCaps {
    mail_store::account::caps(reads, account)
        .await
        .or_log("the account's capabilities could not be read")
        .flatten()
        .unwrap_or_else(|| mail_logic::act::local_caps(now))
}

/// Apply one resolved operation: locally, and to the server when it has a server half.
///
/// Returns what it takes to undo it, which the caller keeps to take it back.
pub async fn perform(store: &Store, thread: ThreadId, op: Op) -> Option<Undo> {
    perform_on(store, thread, Target::Threads(vec![thread]), op).await
}

/// [`perform`], on `target` within `thread`: the conversation whole, or some of its messages,
/// as opening one message of a list of single messages reads that message and not the rest.
pub async fn perform_on(store: &Store, thread: ThreadId, target: Target, op: Op) -> Option<Undo> {
    let accounts = crate::gather::acting_accounts_of(store).await;
    let performed = async {
        let mut write = store.write().await?;
        let performed = perform_with(&mut write, &accounts, thread, target, op).await?;
        write.commit().await?;
        Ok::<_, StoreError>(performed)
    };
    performed
        .await
        .or_log("an operation could not be applied")
        .flatten()
}

/// [`perform_on`], over accounts already read, in the transaction the caller holds: for many
/// operations in a row. The caller commits it, or drops it to write nothing.
///
/// The conversation is read, the operation decided ([`mail_logic::act::act`]) and written in one
/// go, so a message that arrives meanwhile is not missed. The server's half is queued with it:
/// an operation the server cannot be told is not done here either, and nothing is left half
/// written, as a folder that cannot be queued is not made (`folder::apply`). That refusal is a
/// [`StoreError::Conflict`], and the caller drops the transaction on it.
pub async fn perform_with(
    write: &mut Write,
    accounts: &Accounts,
    thread: ThreadId,
    target: Target,
    op: Op,
) -> Result<Option<Undo>, StoreError> {
    let Some(acted) = decide(write, accounts, thread, target, op).await? else {
        return Ok(None);
    };
    crate::write::commit(write, &acted.commit)
        .await
        .map_err(refused)?;
    Ok(Some(acted.undo))
}

/// One operation on `thread`, decided over the store as it stands in the caller's transaction.
async fn decide(
    reads: &mut impl Reads,
    accounts: &Accounts,
    thread: ThreadId,
    target: Target,
    op: Op,
) -> Result<Option<mail_logic::act::Acted>, StoreError> {
    let Some(view) = crate::gather::thread_view(reads, thread).await? else {
        return Ok(None);
    };
    let Some(account) = view.messages.first().map(|m| m.account.clone()) else {
        return Ok(None);
    };
    let junk_labels: Vec<_> = crate::gather::junk_label(reads, &account)
        .await?
        .map(|label| (account, label))
        .into_iter()
        .collect();
    let views = [view];
    let snapshot = ActSnapshot {
        threads: &views,
        accounts,
        junk_labels: &junk_labels,
    };
    Ok(mail_logic::act::act(&snapshot, &[Act { thread, target, op }], Timestamp::now()).pop())
}

/// Delete forever what `thread` holds in Trash or Spam, here and on the server. Returns the
/// messages it removed; `None` when there were none.
///
/// The deletion is queued while the store still knows where each message is, and the messages
/// removed in the same commit (`Resolve::BeforeForward`); nothing is returned to undo it.
pub async fn destroy(
    write: &mut Write,
    thread: ThreadId,
) -> Result<Option<Vec<MessageId>>, StoreError> {
    destroy_target(write, thread, Target::Threads(vec![thread])).await
}

/// [`destroy`], for `messages` of `thread` alone: those of them in Trash or Spam are deleted
/// forever, and the rest of the conversation stays. What erasing Trash and Spam by themselves
/// uses ([`crate::erase`]), which picks messages by how long each has been there.
pub async fn destroy_messages(
    write: &mut Write,
    thread: ThreadId,
    messages: Vec<MessageId>,
) -> Result<Option<Vec<MessageId>>, StoreError> {
    destroy_target(write, thread, Target::Messages(messages)).await
}

/// [`destroy`] and [`destroy_messages`]: Delete forever on `target` within `thread`.
async fn destroy_target(
    write: &mut Write,
    thread: ThreadId,
    target: Target,
) -> Result<Option<Vec<MessageId>>, StoreError> {
    let accounts = crate::gather::acting_accounts(write).await;
    let Some(acted) = decide(write, &accounts, thread, target, Op::Destroy).await? else {
        return Ok(None);
    };
    let gone: Vec<MessageId> = acted
        .commit
        .forward
        .changes
        .iter()
        .filter_map(|change| match change {
            Change::MessageDelete(m) => Some(*m),
            _ => None,
        })
        .collect();
    if gone.is_empty() {
        return Ok(None);
    }
    // Not removed here either when the server cannot be told: a message gone here and left there
    // comes back with the next sync, and meanwhile says it was deleted.
    crate::write::commit(write, &acted.commit)
        .await
        .map_err(refused)?;
    Ok(Some(gone))
}

#[cfg(test)]
mod tests;
