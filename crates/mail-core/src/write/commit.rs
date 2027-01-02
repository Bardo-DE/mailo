//! A decision written whole: the local change, the work queued for the server, and the rows
//! beside them, in the caller's transaction.

use mail_domain::commit::Written;
use mail_domain::{ChangeId, Commit, Expect, OutboxId, Patch, Resolve, Row, Unplaced};
use mail_store::{StoreError, Write, draft, junk, key, outbox};

use super::{apply, enqueue};

/// Why a commit was refused.
///
/// A refused commit may have written part of what it was asked: the transaction is the caller's,
/// and dropping it, rather than committing, is what leaves nothing written.
#[derive(Debug, thiserror::Error)]
pub enum CommitError {
    /// What the decision was made over has changed since ([`Expect`]): the draft was saved,
    /// sent or removed while the person waited.
    #[error("what the commit was decided over has changed")]
    Stale,
    /// Work that must be queued ([`Unplaced::Rollback`]) names nothing the server holds.
    #[error("nothing the server holds is named by the work to queue")]
    NotQueued,
    /// The store refused a write or could not be read.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Writes `commit` in the caller's transaction, in order: what is expected ([`Row::Expect`]) is
/// checked before anything is written; work queued to be resolved before the patch
/// ([`Resolve::BeforeForward`]); the patch; work queued after it; then each of the other rows,
/// in the order they are given. What was queued, and whether the keys or certificates held
/// changed, is returned. [`CommitError::Stale`] when an expectation no longer holds, and
/// [`CommitError::NotQueued`] when work asked to be queued ([`Unplaced::Rollback`]) names nothing
/// the server holds; the caller drops its transaction to write nothing.
///
/// A [`Row::Withdrawn`] takes back the entry queued for the act whose patch was `forward`, if the
/// server has not been tried with it, and puts back what its undo says, including the whole
/// messages and drafts it restores. The act is found by `forward` alone; `inverse` is not read.
pub async fn commit(write: &mut Write, commit: &Commit) -> Result<Written, CommitError> {
    for row in &commit.rows {
        if let Row::Expect(expect) = row {
            expecting(write, expect).await?;
        }
    }
    let mut queued: Vec<Option<OutboxId>> = vec![None; commit.queue.len()];
    queue_all(write, commit, Resolve::BeforeForward, &mut queued).await?;
    apply(write, &commit.account, &commit.forward, commit.at).await?;
    queue_all(write, commit, Resolve::AfterForward, &mut queued).await?;
    let mut keys_changed = false;
    for row in &commit.rows {
        keys_changed |= write_row(write, commit, row).await?;
    }
    Ok(Written {
        queued,
        keys_changed,
    })
}

/// Whether `expect` still holds of what is stored.
async fn expecting(write: &mut Write, expect: &Expect) -> Result<(), CommitError> {
    let held = match expect {
        Expect::Draft { draft, .. } => draft::get(write, *draft).await?,
    };
    mail_logic::commit::expected(
        expect,
        held.as_ref().map(|held| (held.updated, &held.state)),
    )
    .then_some(())
    .ok_or(CommitError::Stale)
}

/// Queues the work of `commit` that is addressed at `when`, each into its place of `queued`.
async fn queue_all(
    write: &mut Write,
    commit: &Commit,
    when: Resolve,
    queued: &mut [Option<OutboxId>],
) -> Result<(), CommitError> {
    for (slot, work) in queued.iter_mut().zip(&commit.queue) {
        if work.resolve != when {
            continue;
        }
        let id = enqueue(
            write,
            &commit.account,
            work.intent.clone(),
            &work.undo,
            work.id,
            commit.at,
        )
        .await?;
        if id.is_none() && work.unplaced == Unplaced::Rollback {
            return Err(CommitError::NotQueued);
        }
        *slot = id;
    }
    Ok(())
}

/// Writes one row of `commit`. Whether it changed the keys or certificates held.
async fn write_row(write: &mut Write, commit: &Commit, row: &Row) -> Result<bool, StoreError> {
    match row {
        Row::JunkTaught {
            account,
            message,
            words,
            judged,
        } => junk::learn(write, account, *message, words, *judged)
            .await
            .map(|_| false),
        Row::JunkSender { message, judged } => junk::sender_judged(write, *message, *judged)
            .await
            .map(|()| false),
        Row::JunkJudged { message } => junk::judged_here(write, *message).await.map(|()| false),
        Row::JunkForgotten {
            account,
            message,
            judged,
        } => junk::forget(write, account, *message, *judged)
            .await
            .map(|_| false),
        Row::Withdrawn { forward, .. } => {
            if let Some(undone) = outbox::withdraw(write, *forward, commit.at).await? {
                let restore = Patch {
                    id: ChangeId::generate(),
                    changes: undone.left,
                };
                apply(write, &commit.account, &restore, commit.at).await?;
            }
            Ok(false)
        }
        Row::SendState { draft, state, at } => draft::set_state(write, *draft, state, *at)
            .await
            .map(|()| false),
        Row::FollowUpHeld {
            draft,
            account,
            message_id,
            thread,
            due,
            set,
        } => draft::hold(
            write,
            &draft::Held {
                draft: *draft,
                account: account.clone(),
                message_id: message_id.clone(),
                thread: *thread,
                at: *due,
                set: *set,
            },
        )
        .await
        .map(|()| false),
        Row::FollowUpReleased { draft } => draft::release(write, *draft).await.map(|_| false),
        Row::KeyLearned(taught) => key::learn(write, taught).await,
        Row::Expect(_) => Ok(false),
    }
}

#[cfg(test)]
mod tests;
