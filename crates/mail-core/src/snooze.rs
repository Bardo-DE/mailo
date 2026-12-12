//! Putting a conversation off until later, and bringing it back.
//!
//! `op_for` returns `None` for `OpKind::Snooze` because `Op::SetSnooze` needs a payload, the
//! instant to come back at; this module supplies it.
//!
//! Nothing is written when a snooze expires. `SnoozeDue` is resolved against `now` at query time,
//! so a conversation returns to the inbox on the stroke whether the client was running or not;
//! a window that is open asks again at [`next_wake`], so its list shows it come back.

use crate::error::CoreError;
use crate::message::MessageError;
use jiff::Timestamp;
use mail_domain::{
    Filter, Op, PageReq, Property, Query, Snooze, Sort, SortDir, Target, ThreadId,
};
use mail_logic::snooze::snooze_until;
use mail_store::{Reads, Store, StoreError, Write};

/// Put a conversation off until `phrase` names, and say when that is.
pub async fn snooze(
    store: &Store,
    thread: ThreadId,
    phrase: &str,
    now: Timestamp,
) -> Result<Timestamp, CoreError> {
    let at = snooze_until(phrase, now, &jiff::tz::TimeZone::system())?;
    let mut write = store.write().await?;
    set(&mut write, thread, Snooze::Until(at), now).await?;
    write.commit().await?;
    Ok(at)
}

/// When the next snoozed conversation comes back: the earliest snooze still ahead of `now`, or
/// `None` with none waiting.
pub async fn next_wake(
    reads: &mut impl Reads,
    now: Timestamp,
) -> Result<Option<Timestamp>, StoreError> {
    let filter = Filter::And(vec![
        Filter::Snoozed,
        Filter::Not(Box::new(Filter::SnoozeDue)),
    ]);
    let mut next = None;
    let mut after = None;
    loop {
        let query = Query {
            filter: filter.clone(),
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq { after, limit: 500 },
        };
        let page = crate::read::threads(reads, &query, now).await?;
        next = page
            .items
            .iter()
            .filter_map(|summary| match summary.snooze {
                Snooze::Until(at) if at > now => Some(at),
                _ => None,
            })
            .chain(next)
            .min();
        match page.next {
            Some(cursor) => after = Some(cursor),
            None => return Ok(next),
        }
    }
}

/// Bring one back now.
pub async fn wake(store: &Store, thread: ThreadId, now: Timestamp) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    set(&mut write, thread, Snooze::Inactive, now).await?;
    write.commit().await?;
    Ok(())
}

/// Pin a conversation, or unpin it if it is already pinned. Says whether it is pinned now.
///
/// Here rather than in a module of its own because pin and snooze are the same shape: thread
/// level, local by construction, and needing a payload that `op_for` cannot supply.
pub async fn pin(store: &Store, thread: ThreadId, now: Timestamp) -> Result<bool, CoreError> {
    let mut write = store.write().await?;
    let summary = crate::read::summary(&mut write, thread)
        .await?
        .ok_or(StoreError::NotFound { what: "thread" })?;
    let op = mail_logic::mailbox_filter::pin_op(&summary, now);
    let pinned = matches!(op, Op::SetPin(mail_domain::Pin::Rank(_)));
    apply(&mut write, thread, op, now).await?;
    write.commit().await?;
    Ok(pinned)
}

/// Apply `Op::SetSnooze` to a thread.
async fn set(
    write: &mut Write,
    thread: ThreadId,
    snooze: Snooze,
    now: Timestamp,
) -> Result<(), CoreError> {
    apply(write, thread, Op::SetSnooze(snooze), now).await
}

/// Apply a thread-level op the way every other operation is applied ([`crate::act`]): decided by
/// [`mail_logic::act::act`] and written in the caller's transaction, which commits it.
///
/// What this is for (a snooze waking, a reminder, a pin) has no server half, so no account's
/// capabilities are consulted: none are given, and the op is decided as local.
///
/// The undo that [`mail_logic::act::act`] makes is dropped here, and nothing says so to the
/// caller: neither a waking snooze nor a sweep of reminders is something the person did to be taken
/// back, and a pin is a toggle. A snooze the person chooses from the menu goes through
/// [`crate::act::perform_on`] and can be taken back.
pub(crate) async fn apply(
    write: &mut Write,
    thread: ThreadId,
    op: Op,
    now: Timestamp,
) -> Result<(), CoreError> {
    let accounts = mail_logic::accounts::Accounts::default();
    let view = crate::gather::thread_view(write, thread)
        .await?
        .ok_or(StoreError::NotFound { what: "thread" })?;
    if view.messages.is_empty() {
        return Err(CoreError::from(MessageError::EmptyConversation));
    }
    let views = [view];
    let snapshot = mail_logic::act::ActSnapshot {
        threads: &views,
        accounts: &accounts,
        junk_labels: &[],
    };
    let acted = mail_logic::act::act(
        &snapshot,
        &[mail_logic::act::Act {
            thread,
            target: Target::Threads(vec![thread]),
            op,
        }],
        now,
    );
    for acted in acted {
        crate::write::commit(write, &acted.commit)
            .await
            .map_err(crate::act::refused)?;
    }
    Ok(())
}
