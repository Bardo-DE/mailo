//! What the person is about to read, for a body pass to fetch first.
//!
//! A body pass fetches what the store has headers for and no body, newest first, a budget at a
//! time. That is the right order for a mailbox nobody is looking at and the wrong one for the
//! conversation on the screen: scrolled to from last month, it waits behind every newer message
//! in the backlog. So the window says what it is showing ([`ask_first`]) and the engine puts
//! those conversations' messages at the front of the pass.
//!
//! The window also says which message it is fetching for itself as it is opened ([`claim`]), so
//! a pass that runs meanwhile does not fetch the same body a second time.
//!
//! # One per client
//!
//! This is the state of the one window of a client, and it is a value, [`Wanted`], that client
//! owns and hands to every pass it runs: two clients (two windows, two tests) do not hear each
//! other. A `mailo watch` is another process, and has a [`Wanted`] of its own that nothing asks
//! anything of, so its passes fetch in the ordinary order. The lists are small (a screenful of
//! conversations, the one or two messages being opened) and replaced or released whole, so a
//! lock held for the length of a copy is all they need.

use mail_domain::{MailboxRef, MessageId, RemoteRef, ThreadId};
use mail_store::{Reads, StoreError, message, remote};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How many conversations the window may ask for. More than a screen and its neighbours is a
/// second backlog, which is what the ordinary order is for.
pub const ASKED: usize = 64;

#[derive(Debug, Default)]
struct Lists {
    first: Vec<ThreadId>,
    /// One entry per claim, so two claims of one message are released one at a time.
    claimed: Vec<MessageId>,
}

/// What one window is about to read and is fetching itself. Cloning it gives another handle on
/// the same lists, which is how a client hands it to its passes.
#[derive(Debug, Clone, Default)]
pub struct Wanted(Arc<Mutex<Lists>>);

impl Wanted {
    fn held(&self) -> MutexGuard<'_, Lists> {
        // Nothing done under the lock can leave it half-changed: a panic elsewhere while it was
        // held is no reason for every later pass to fail.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The conversations to fetch bodies for first, most wanted first. Replaces what was asked
    /// before; past [`ASKED`] is dropped.
    pub fn ask_first(&self, threads: &[ThreadId]) {
        let mut wanted = self.held();
        wanted.first.clear();
        wanted.first.extend(threads.iter().take(ASKED).copied());
    }

    /// What [`Wanted::ask_first`] last asked for.
    pub fn first(&self) -> Vec<ThreadId> {
        self.held().first.clone()
    }

    /// Being fetched now by the window itself, until the returned [`Claim`] is dropped.
    pub fn claim(&self, message: MessageId) -> Claim {
        self.held().claimed.push(message);
        Claim {
            wanted: self.clone(),
            message,
        }
    }

    /// The messages claimed now.
    pub fn claimed(&self) -> Vec<MessageId> {
        self.held().claimed.clone()
    }
}

/// A message being fetched by the window. Dropping it gives the message back to the passes.
#[derive(Debug)]
#[must_use = "the claim ends when this is dropped"]
pub struct Claim {
    wanted: Wanted,
    message: MessageId,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut wanted = self.wanted.held();
        if let Some(at) = wanted.claimed.iter().position(|id| *id == self.message) {
            wanted.claimed.remove(at);
        }
    }
}

/// What a body pass over `mailbox` fetches, in order, at most `limit`: [`ahead`] over the store's
/// backlog, less what the window is fetching for itself. Beside it, how many at the front are
/// the wanted conversations', which the caller keeps in front. Every protocol's body pass asks
/// this, so none of them fetches a claimed body a second time.
///
/// The backlog holds only messages dated at `since` or later, where it is given: an account
/// downloaded only so far back. The conversations on the screen are wanted whatever their age,
/// as one opened is: the window is how far back a pass reaches by itself, not what may be read.
pub async fn backlog(
    wanted: &Wanted,
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
    since: Option<jiff::Timestamp>,
    limit: u32,
) -> Result<(Vec<RemoteRef>, usize), StoreError> {
    let asked = wanted.first();
    let found = message::unfetched_in_threads(reads, &mailbox.account, &asked, limit).await?;
    let ids: Vec<MessageId> = found.iter().map(|(_, message)| *message).collect();
    let at: HashMap<MessageId, RemoteRef> = remote::addresses_in(reads, mailbox, &ids)
        .await?
        .into_iter()
        .collect();
    // A wanted message with no address in this mailbox is not this pass's to fetch.
    let hinted = found
        .into_iter()
        .filter_map(|(thread, message)| at.get(&message).map(|remote| (thread, remote.clone())))
        .collect();
    let rest = remote::unfetched_in(reads, mailbox, since, limit).await?;
    let (mut order, mut first) = ahead(&asked, hinted, rest, limit as usize);
    let claimed = wanted.claimed();
    if !claimed.is_empty() {
        // A claim is the window's, made in whatever store it reads: one this store does not
        // hold — gone since, or never here — has no address, and is not this pass's to leave out.
        let taken: Vec<RemoteRef> = remote::addresses_of_each(reads, &claimed)
            .await?
            .into_iter()
            .map(|(_, remote)| remote)
            .collect();
        first -= order[..first].iter().filter(|r| taken.contains(r)).count();
        order.retain(|remote| !taken.contains(remote));
    }
    Ok((order, first))
}

/// The order a body pass fetches in: the wanted conversations' messages first, in the order the
/// conversations were asked for, then the rest of the backlog as the store gave it, each address
/// once, and no more than `limit` in all.
///
/// `hinted` is each wanted message beside its conversation, newest first within one, as
/// [`message::unfetched_in_threads`] answers; `rest` is [`remote::unfetched_in`]'s answer. Returns the
/// order and how many at its front came from `hinted`, which the caller keeps in front.
pub fn ahead<R: PartialEq + Clone>(
    asked: &[ThreadId],
    mut hinted: Vec<(ThreadId, R)>,
    rest: Vec<R>,
    limit: usize,
) -> (Vec<R>, usize) {
    // Stable, so the store's newest-first order within a conversation survives.
    hinted.sort_by_key(|(thread, _)| asked.iter().position(|it| it == thread));
    let mut order: Vec<R> = Vec::new();
    for (_, remote) in hinted {
        if order.len() == limit {
            break;
        }
        if !order.contains(&remote) {
            order.push(remote);
        }
    }
    let first = order.len();
    for remote in rest {
        if order.len() == limit {
            break;
        }
        if !order.contains(&remote) {
            order.push(remote);
        }
    }
    (order, first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(n: u128) -> ThreadId {
        ThreadId::from_uuid(uuid::Uuid::from_u128(n))
    }

    #[test]
    fn the_wanted_come_first_in_the_order_they_were_asked_for() {
        let (a, b) = (thread(1), thread(2));
        let hinted = vec![(a, "a-new"), (b, "b-new"), (a, "a-old")];
        let (order, first) = ahead(&[b, a], hinted, vec!["newest", "a-new", "older"], 10);
        assert_eq!(order, ["b-new", "a-new", "a-old", "newest", "older"]);
        assert_eq!(first, 3);
    }

    #[test]
    fn nothing_asked_is_the_backlog_as_it_was() {
        let (order, first) = ahead::<&str>(&[], vec![], vec!["one", "two"], 10);
        assert_eq!(order, ["one", "two"]);
        assert_eq!(first, 0);
    }

    #[test]
    fn the_limit_counts_the_wanted_and_the_rest_together() {
        let a = thread(1);
        let hinted = vec![(a, "a1"), (a, "a2")];
        assert_eq!(
            ahead(&[a], hinted.clone(), vec!["r1", "r2"], 3).0,
            ["a1", "a2", "r1"]
        );
        assert_eq!(ahead(&[a], hinted, vec!["r1"], 1), (vec!["a1"], 1));
    }

    #[test]
    fn a_claim_lasts_until_it_is_dropped() {
        let wanted = Wanted::default();
        let message = MessageId::from_uuid(uuid::Uuid::from_u128(0xc1a1));
        let held = wanted.claim(message);
        let again = wanted.claim(message);
        assert!(wanted.claimed().contains(&message));
        drop(held);
        assert!(
            wanted.claimed().contains(&message),
            "the second claim still holds it"
        );
        drop(again);
        assert!(!wanted.claimed().contains(&message));
    }

    #[test]
    fn asking_again_replaces_and_is_bounded() {
        let wanted = Wanted::default();
        let many: Vec<ThreadId> = (1..=(ASKED as u128 + 10)).map(thread).collect();
        wanted.ask_first(&many);
        assert_eq!(wanted.first().len(), ASKED);
        wanted.ask_first(&many[..2]);
        assert_eq!(wanted.first(), many[..2]);
        wanted.ask_first(&[]);
    }

    #[test]
    fn two_values_do_not_hear_each_other_and_a_clone_is_the_same_one() {
        let (one, other) = (Wanted::default(), Wanted::default());
        one.ask_first(&[thread(1)]);
        let message = MessageId::from_uuid(uuid::Uuid::from_u128(0xc1a2));
        let claim = one.clone().claim(message);
        assert_eq!(one.first(), [thread(1)]);
        assert!(one.claimed().contains(&message));
        assert!(other.first().is_empty());
        assert!(other.claimed().is_empty());
        drop(claim);
        assert!(one.claimed().is_empty());
    }
}
