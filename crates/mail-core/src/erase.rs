//! Erasing Trash and Spam by themselves: after a day, a week or a month there, and, under
//! "Delete deletes it now", as soon as a deleted message has reached the server's Trash.
//!
//! Erasing is Delete forever ([`crate::act::destroy_messages`]), so the rule that keeps it safe
//! holds here too: only mail in Trash or Spam is ever erased, and [`mail_domain::Op::Destroy`]
//! refuses anything else. Delete itself still moves to Trash, with its Undo, under either
//! setting; "deletes it now" marks what it moved ([`mark_deleted`]), and the next sweep after the
//! move has reached the server erases it. A move still on its way, or one the server has not yet
//! said where it put, waits: a deletion sent to where the message was would find nothing, and the
//! message would come back.
//!
//! How long a message has been there is counted from when a sweep first found it there, not from
//! its date ([`mail_store::message::binned`]): a message from years ago deleted today has been in Trash for
//! no time at all. A message restored and deleted again starts again.

use mail_logic::erase::{Delete, Policy};

use crate::error::Logged;
use futures_util::StreamExt as _;
use jiff::Timestamp;
use mail_domain::{Change, MailboxRole, MessageId, ThreadId};
use mail_logic::undo::Undo;
use mail_store::message::Binned;
use mail_store::{Reads, Store, StoreError, Write};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// How long a message Delete sent to Trash to be erased at once is kept first, so Undo can still
/// bring it back.
pub const UNDO_GRACE: jiff::SignedDuration = jiff::SignedDuration::from_secs(30);

/// Whether a binned message is where the server says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// No change to it is waiting to be sent, and its address on the server is known.
    Yes,
    /// A move to it, or some other change, is still on its way: erasing now would be sent to
    /// where it was.
    Pending,
    /// No change to it is waiting, and the store holds no address for it: the server has not
    /// said where it put it yet, or its account has no server at all (local folders).
    Unplaced,
}

/// Whether `binned` is erased now under `policy`. Pure, so the whole table is a test.
///
/// Only a message whose place the server has confirmed is erased, or one wholly here
/// (`local`: its account has no server). A message marked by Delete is erased at once only
/// while Delete still means "now" and only from Trash; otherwise it waits like any other.
pub fn due(
    policy: &Policy,
    binned: &Binned,
    settled: Settled,
    local: bool,
    now: Timestamp,
) -> bool {
    let confirmed = match settled {
        Settled::Yes => true,
        Settled::Unplaced => local,
        Settled::Pending => false,
    };
    if !confirmed {
        return false;
    }
    let keep = match binned.role {
        MailboxRole::Trash => {
            if binned.soon && policy.delete == Delete::Now {
                // Not before the Undo the Delete offered has run out: erased at once, it would
                // leave Undo nothing to bring back.
                return now.duration_since(binned.since) >= UNDO_GRACE;
            }
            policy.trash
        }
        MailboxRole::Spam => policy.spam,
        _ => return false,
    };
    keep.span()
        .is_some_and(|span| now.duration_since(binned.since) >= span)
}

/// Whether each of `binned` is where the server says it is: a change still waiting to be sent for
/// it, or an address on the server.
async fn settled(reads: &mut impl Reads, binned: &[Binned]) -> Result<Vec<Settled>, StoreError> {
    let threads: BTreeSet<ThreadId> = binned.iter().map(|one| one.thread).collect();
    let mut pending = Vec::new();
    for thread in threads {
        pending.extend(mail_store::outbox::pending_for_thread(reads, thread).await?);
    }
    let waiting: HashSet<MessageId> = pending.into_iter().map(|pending| pending.message).collect();
    let mut addressed = Vec::with_capacity(binned.len());
    for one in binned {
        addressed.push(mail_store::remote::is_addressed(reads, one.message).await?);
    }
    Ok(binned
        .iter()
        .zip(addressed)
        .map(
            |(one, addressed)| match (waiting.contains(&one.message), addressed) {
                (true, _) => Settled::Pending,
                (false, true) => Settled::Yes,
                (false, false) => Settled::Unplaced,
            },
        )
        .collect())
}

/// The messages `policy` says are due, by conversation, read in a snapshot of their own.
async fn due_by_thread(
    store: &Store,
    local: &[mail_domain::AccountId],
    policy: &Policy,
    now: Timestamp,
) -> Result<BTreeMap<ThreadId, Vec<MessageId>>, StoreError> {
    let mut read = store.read().await?;
    let binned = mail_store::message::binned(&mut read).await?;
    let states = settled(&mut read, &binned).await?;
    Ok(binned
        .iter()
        .zip(states)
        .filter(|(one, settled)| due(policy, one, *settled, local.contains(&one.account), now))
        .fold(BTreeMap::new(), |mut by_thread, (one, _)| {
            by_thread
                .entry(one.thread)
                .or_insert_with(Vec::new)
                .push(one.message);
            by_thread
        }))
}

/// Erase what `policy` says is due, here and on the server (the deletion leaves with the next
/// pass). Returns the messages erased. Nothing is read or written when the policy is
/// [`Policy::idle`]. Each conversation's messages are erased in a write of their own.
pub async fn sweep(
    store: &Store,
    accounts: &mail_logic::accounts::Accounts,
    policy: &Policy,
    now: Timestamp,
) -> Vec<MessageId> {
    if policy.idle() {
        return Vec::new();
    }
    let Some(by_thread) = due_by_thread(store, &accounts.local(), policy, now)
        .await
        .or_log("what is in Trash and Spam could not be read")
    else {
        return Vec::new();
    };
    futures_util::stream::iter(by_thread)
        .then(|(thread, messages)| async move {
            let destroyed = async {
                let mut write = store.write().await?;
                let destroyed = crate::act::destroy_messages(&mut write, thread, messages).await?;
                write.commit().await?;
                Ok::<_, StoreError>(destroyed)
            };
            destroyed
                .await
                .or_log("a deletion could not be applied")
                .flatten()
        })
        .collect::<Vec<Option<Vec<MessageId>>>>()
        .await
        .into_iter()
        .flatten()
        .flatten()
        .collect()
}

/// Mark what `undos` moved to Trash to be erased as soon as the server holds it there: Delete,
/// under [`Delete::Now`]. Anything else they did is left alone.
pub async fn mark_deleted(
    write: &mut Write,
    undos: &[Undo],
    now: Timestamp,
) -> Result<(), StoreError> {
    let trashed: Vec<MessageId> = undos
        .iter()
        .flat_map(|undo| &undo.forward.changes)
        .filter_map(|change| match change {
            Change::MessageMailbox(message, MailboxRole::Trash) => Some(*message),
            _ => None,
        })
        .collect();
    if trashed.is_empty() {
        return Ok(());
    }
    mail_store::message::erase_soon(write, &trashed, now).await
}

#[cfg(test)]
mod tests;
