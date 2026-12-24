//! What a sync pass decides, as functions of what it has read.
//!
//! [`Courier::survey`](super::Courier::survey) and [`Courier::sweep`](super::Courier::sweep) read
//! the store and the server, ask the functions here what to do, and do it. None of these reads a store, draws a
//! clock or touches a connection: each is given the state it decides over, so a table can test
//! it, and the loop that calls them is left with the reads and the writes.

use crate::runtime::wanted::by_band;
use jiff::Timestamp;
use mail_domain::{RemoteRef, SyncCursor, UidValidity};
use std::collections::HashSet;
use std::time::Duration;

/// What the store holds of one mailbox, and what a pass decides its survey from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MailboxState {
    /// The state up to which everything the server listed is held ([`mail_store::sync::held_through`]).
    pub held_through: Option<SyncCursor>,
    /// The cursor the last write left ([`mail_store::sync::cursor`]).
    pub cursor: Option<SyncCursor>,
    /// When the whole listing for deletions was last made (`Swept::expunges`).
    pub expunges_swept: Option<Timestamp>,
}

/// Where the next survey of a mailbox may start from, rather than at the beginning: the state up
/// to which everything the server listed is held.
///
/// Nothing when there is no such state, when the server numbered the mailbox afresh since, or
/// when the listing for deletions is due: a whole listing is what gives the pass a full picture
/// of what the server holds, so one is made on that schedule and not on every pass.
pub(super) fn resume_point(
    state: &MailboxState,
    expunges_every: Duration,
    now: Timestamp,
) -> Option<SyncCursor> {
    let held @ SyncCursor::Imap {
        uidvalidity,
        uidnext,
        ..
    } = state.held_through.as_ref()?
    else {
        return None;
    };
    // A zero is the server not saying; resuming from it would name nothing.
    if *uidvalidity == 0 || *uidnext == 0 {
        return None;
    }
    if UidValidity::between(state.cursor.as_ref(), held) == UidValidity::Reset {
        return None;
    }
    if due(state.expunges_swept, expunges_every, now) {
        return None;
    }
    Some(held.clone())
}

/// Whether a survey that began part-way and left the cursor where it was may have found nothing
/// new, which only the addresses it listed can say ([`all_held`]). The server answers a request
/// for what is past the last UID with the last message it has, held already, so "nothing" is not
/// an empty answer.
pub(super) fn may_have_found_nothing(
    resumed: bool,
    fresh: &SyncCursor,
    before: Option<&SyncCursor>,
) -> bool {
    resumed && Some(fresh) == before
}

/// Whether every address a survey listed is held already.
pub(super) fn all_held(listed: &[(RemoteRef, u64)], held: &HashSet<RemoteRef>) -> bool {
    listed.iter().all(|(remote, _)| held.contains(remote))
}

/// What to fetch headers for, in the order to fetch them: the survey's listing, less what is
/// already mapped and less what could not be read when last asked for, newest first, and the
/// smaller bands ahead of the larger.
///
/// The survey is *everything on the server*, which is the right answer to "what exists" and the
/// wrong one to "what should I fetch". It comes newest first.
pub(super) fn headers_wanted(
    mut listed: Vec<(RemoteRef, u64)>,
    held: &HashSet<RemoteRef>,
    resting: &HashSet<RemoteRef>,
) -> Vec<(RemoteRef, u64)> {
    listed.retain(|(remote, _)| !held.contains(remote) && !resting.contains(remote));
    by_band(&mut listed);
    listed
}

/// What one operation fetches headers for: the messages of `wanted` that fit in the band ending
/// at `edge`, in order, at most `left`.
pub(super) fn header_batch(wanted: &[(RemoteRef, u64)], edge: u64, left: usize) -> Vec<RemoteRef> {
    wanted
        .iter()
        .filter(|(_, size)| *size <= edge)
        .take(left)
        .map(|(remote, _)| remote.clone())
        .collect()
}

/// The state to remember as held through, once everything the survey listed is held: where the
/// cursor stands, without its modseq (this is a place to start listing from, and the sweep owns
/// that). Nothing when the cursor is not an IMAP one, or the state is remembered already.
pub(super) fn held_mark(
    cursor: &Option<SyncCursor>,
    held_through: &Option<SyncCursor>,
) -> Option<SyncCursor> {
    let Some(SyncCursor::Imap {
        uidvalidity,
        uidnext,
        ..
    }) = cursor
    else {
        return None;
    };
    let through = SyncCursor::Imap {
        uidvalidity: *uidvalidity,
        uidnext: *uidnext,
        modseq: None,
    };
    (held_through.as_ref() != Some(&through)).then_some(through)
}

/// Whether a periodic task is due.
///
/// Never having run counts as due, so a fresh account sweeps once immediately rather than
/// waiting out a full interval before it can show a flag change.
pub(super) fn due(last: Option<Timestamp>, every: Duration, now: Timestamp) -> bool {
    let Some(last) = last else {
        return true;
    };
    match jiff::SignedDuration::try_from(every) {
        Ok(delta) => now.duration_since(last) >= delta,
        // An interval too large for SignedDuration is not a reason to sweep constantly.
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests;
