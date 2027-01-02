//! Putting a conversation off until later, and bringing it back.
//!
//! `op_for` returns `None` for `OpKind::Snooze` because `Op::SetSnooze` needs a payload, the
//! instant to come back at; this module supplies it.
//!
//! Nothing is written when a snooze expires. `SnoozeDue` is resolved against `now` at query time,
//! so a conversation returns to the inbox on the stroke whether the client was running or not;
//! a window that is open asks again at [`next_wake`], so its list shows it come back. Until it is
//! opened, or leaves the inbox, it is on top of the inbox ([`back`]), and its coming back is said
//! once ([`announce_back`]).

use crate::error::CoreError;
use jiff::Timestamp;
use mail_domain::{
    Filter, MailboxRole, On, Op, PageReq, Property, Query, Snooze, Sort, SortDir, ThreadId,
    ThreadSummary,
};
use mail_logic::act::Refused;
use mail_logic::notify::{Heard, Notifier, Whom, back_from_snooze};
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
    set(&mut write, thread, Op::SetSnooze(Snooze::Until(at)), now).await?;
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

/// The conversations `query` fits whose snooze has ended and has not been seen, whatever page of
/// the list they would fall on.
pub async fn back(
    reads: &mut impl Reads,
    query: &Query,
    now: Timestamp,
) -> Result<Vec<ThreadSummary>, StoreError> {
    // Found by their own index first: with none, the list's filter is not read through.
    if mail_store::thread::snoozed_due(reads, now)
        .await?
        .is_empty()
    {
        return Ok(Vec::new());
    }
    let mut asked = Query {
        filter: Filter::And(vec![query.filter.clone(), Filter::SnoozeDue]),
        sort: query.sort,
        page: PageReq {
            after: None,
            limit: 500,
        },
    };
    let mut found = Vec::new();
    loop {
        let page = crate::read::threads(reads, &asked, now).await?;
        found.extend(page.items);
        match page.next {
            Some(cursor) => asked.page.after = Some(cursor),
            None => return Ok(found),
        }
    }
}

/// Claim every snooze that has ended and is not yet said, and say through `notifier` which
/// conversations are back in the inbox, to whom `whom` says and for the accounts that are not
/// muted. With no notifier they are claimed and nothing is shown.
///
/// The claim is kept with the conversation, so each ending is said once, by whichever sweep of
/// whichever process comes first, and never after a restart.
pub async fn announce_back(
    store: &Store,
    notifier: Option<&dyn Notifier>,
    whom: Whom,
    now: Timestamp,
) -> Result<(), CoreError> {
    // Looked for first without the writer, which this is asked for far more often than it finds.
    let mut read = store.read().await?;
    if mail_store::thread::unsaid_wakes(&mut read, now)
        .await?
        .is_empty()
    {
        return Ok(());
    }
    drop(read);
    let mut write = store.write().await?;
    let ids = mail_store::thread::unsaid_wakes(&mut write, now).await?;
    for id in &ids {
        mail_store::thread::set_wake_said(&mut write, *id).await?;
    }
    let mut said = Vec::new();
    if let Some(notifier) = notifier {
        let interest = notifier.interest();
        let heard = crate::notify::heard_of(whom, &mut write).await;
        for summary in crate::read::summaries_of(&mut write, &ids).await? {
            let from_heard = matches!(heard, Heard::Everyone)
                || summary
                    .participants
                    .iter()
                    .any(|from| heard.hears(&from.email));
            if summary.mailboxes.contains(MailboxRole::Inbox)
                && from_heard
                && crate::notify::account_heard(&mut write, &summary.account, &interest).await?
            {
                said.push(summary);
            }
        }
    }
    write.commit().await?;
    if let Some(notifier) = notifier {
        for notification in back_from_snooze(&said) {
            notifier.show(&notification);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;

/// Bring one back now.
pub async fn wake(store: &Store, thread: ThreadId, now: Timestamp) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    set(&mut write, thread, Op::SetSnooze(Snooze::Inactive), now).await?;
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
        .ok_or(Refused::Gone)?;
    let op = mail_logic::mailbox_filter::pin_op(&summary, now);
    let pinned = matches!(op, Op::SetPin(mail_domain::Pin::Rank(_)));
    set(&mut write, thread, op, now).await?;
    write.commit().await?;
    Ok(pinned)
}

/// Set what is a conversation's own (its snooze, its pin, its reminder) as every other operation is
/// done ([`crate::act::perform_in`]), in the caller's transaction, which commits it. One that is so
/// already is done.
///
/// What takes it back is dropped, and nothing says so to the caller: neither a waking snooze nor a
/// sweep of reminders is something the person did to be taken back, and a pin is a toggle. A snooze
/// the person chooses from the menu is an act of theirs and can be taken back.
pub(crate) async fn set(
    write: &mut Write,
    thread: ThreadId,
    op: Op,
    now: Timestamp,
) -> Result<(), CoreError> {
    match crate::act::perform_in(write, On::Conversation(thread), op, now).await {
        Ok(_) | Err(CoreError::Act(Refused::Already)) => Ok(()),
        Err(why) => Err(why),
    }
}
