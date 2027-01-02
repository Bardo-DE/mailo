//! Remind me if no reply.
//!
//! A conversation the user has written to can carry a reminder ([`FollowUp`]): if nobody else
//! has written by a time the user chose, the conversation comes back to the top of the inbox,
//! marked "No reply yet", and a notification says so. If someone did write, the reminder goes
//! quietly.
//!
//! Nothing here runs on a timer of its own. [`sweep`] is a pass over the store — the
//! reminders, their conversations' messages and the user's own addresses — and whoever is
//! running calls it: the window at launch and again when the next reminder comes due, and
//! `mailo watch` after each pass. A reminder that came due while mailo was closed is caught up
//! by the first sweep after it opens, and because coming back is a change of state
//! ([`FollowUp::Returned`]) made once, it is announced once, by whichever sweep made it.
//!
//! "A reply" is any message in the conversation from an address that is not one of the user's
//! own, dated after the reminder was set. Its place does not matter: an answer filed by a rule
//! is still an answer.
//!
//! A reminder asked for in the composer waits in `follow_up_held` (migration 0027) until its
//! message has left: a reply joins its conversation once the outbox has sent it, a new message
//! the conversation its copy lands in when the Sent folder is next synced, or at once on an
//! account with no Sent folder (POP3), whose copy is kept here as it is sent. One whose copy is
//! never found is let go a week after it was due.

use crate::error::{CoreError, Logged};
use jiff::Timestamp;
use mail_domain::{Filter, FollowUp, MailboxRole, Op, Snooze, ThreadId, ThreadSummary};
use mail_logic::follow_up::{in_scope, remind, replied};
use mail_logic::notify::{Notification, Notifier, Opens};
use mail_store::{Reads, Store, StoreError, Write};

use held::landed;
pub use held::{Held, after_queue, held, hold, release};

/// How long after it was due a composer's reminder still waits for its message to be found.
const STALE: jiff::SignedDuration = jiff::SignedDuration::from_hours(24 * 7);

/// Every conversation with a reminder, soonest due first.
async fn reminders(reads: &mut impl Reads) -> Result<Vec<ThreadSummary>, StoreError> {
    let rows = mail_store::thread::follow_ups(reads).await?;
    crate::read::summaries(reads, rows).await
}

/// The conversations whose reminder came back with no reply, most recently returned first, for
/// the top of the inbox. What cannot be read is logged and lists nothing.
///
/// Only while the conversation is still somewhere a person looks: in the inbox or in Sent, and
/// not snoozed away. Trashing it or snoozing it is the user's answer to the reminder, so the row
/// leaves the way any other row would; archiving it ends the reminder ([`Op::Archive`]).
pub async fn returned(
    reads: &mut impl Reads,
    within: &Filter,
    now: Timestamp,
) -> Vec<ThreadSummary> {
    let mut back: Vec<ThreadSummary> = reminders(reads)
        .await
        .or_log_default("the reminders could not be read")
        .into_iter()
        .filter(|summary| matches!(summary.follow_up, FollowUp::Returned { .. }))
        .filter(|summary| {
            summary.mailboxes.contains(MailboxRole::Inbox)
                || summary.mailboxes.contains(MailboxRole::Sent)
        })
        .filter(|summary| !matches!(summary.snooze, Snooze::Until(at) if at > now))
        .filter(|summary| in_scope(summary, within, now))
        .collect();
    // The store lists them soonest due first; the one that came back last goes on top.
    back.reverse();
    back
}

/// Every conversation with a reminder, soonest due first: the Waiting place. What cannot be read
/// is logged and lists nothing.
pub async fn waiting(
    reads: &mut impl Reads,
    within: &Filter,
    now: Timestamp,
) -> Vec<ThreadSummary> {
    reminders(reads)
        .await
        .or_log_default("the reminders could not be read")
        .into_iter()
        .filter(|summary| in_scope(summary, within, now))
        .collect()
}

/// What one [`sweep`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Swept {
    /// Conversations whose reminder came due with no reply, as they now are.
    pub returned: Vec<ThreadSummary>,
    /// Conversations whose reminder went because someone replied.
    pub cleared: Vec<ThreadId>,
    /// Conversations a composer's reminder joined.
    pub attached: Vec<ThreadId>,
}

impl Swept {
    /// Whether the sweep changed anything the window shows.
    pub fn changed(&self) -> bool {
        !(self.returned.is_empty() && self.cleared.is_empty() && self.attached.is_empty())
    }
}

/// Move every reminder on to where `now` puts it, in one transaction of its own: see
/// [`sweep_in`].
pub async fn sweep(store: &Store, now: Timestamp) -> Result<Swept, CoreError> {
    let mut write = store.write().await?;
    let swept = sweep_in(&mut write, now).await?;
    write.commit().await?;
    Ok(swept)
}

/// Move every reminder on to where `now` puts it: a held one onto its conversation once its
/// message has left, a reply's arrival clears one, and one due with no reply comes back.
///
/// Each change is decided like the user's own ([`mail_logic::act::act`]), local by construction,
/// and none is put on anyone's undo stack: the user did not do them. The caller commits.
pub async fn sweep_in(write: &mut Write, now: Timestamp) -> Result<Swept, CoreError> {
    let mut swept = Swept::default();
    for held in held(write).await {
        match landed(write, &held).await? {
            Some(thread) => {
                if !moved_on(write, thread, remind(held.at, held.set), now).await? {
                    continue;
                }
                release(write, held.draft).await?;
                swept.attached.push(thread);
            }
            None if held.at + STALE <= now => release(write, held.draft).await?,
            None => {}
        }
    }
    let own = crate::notify::own_addresses(write).await?;
    for summary in reminders(write).await? {
        let set = match summary.follow_up {
            FollowUp::Until { set, .. } | FollowUp::Returned { set, .. } => set,
            FollowUp::Inactive => continue,
        };
        let Some((_, messages)) = crate::read::conversation(write, summary.id).await? else {
            continue;
        };
        let next = match summary.follow_up {
            _ if replied(&messages, &own, set) => FollowUp::Inactive,
            FollowUp::Until { at, set } if at <= now => FollowUp::Returned { at, set },
            other => other,
        };
        if next == summary.follow_up {
            continue;
        }
        if !moved_on(write, summary.id, Op::SetFollowUp(next), now).await? {
            continue;
        }
        match next {
            FollowUp::Inactive => swept.cleared.push(summary.id),
            FollowUp::Returned { .. } => swept.returned.push(ThreadSummary {
                follow_up: next,
                ..summary
            }),
            FollowUp::Until { .. } => {}
        }
    }
    Ok(swept)
}

/// Do `op` to `thread`, and whether it was done. One conversation refused, as one of an account
/// whose row will not read is, is logged and keeps no other from being swept.
async fn moved_on(
    write: &mut Write,
    thread: ThreadId,
    op: Op,
    now: Timestamp,
) -> Result<bool, CoreError> {
    match crate::snooze::set(write, thread, op, now).await {
        Ok(()) => Ok(true),
        Err(CoreError::Act(why)) => {
            log::warn!("a reminder could not be moved on: {why}");
            Ok(false)
        }
        Err(other) => Err(other),
    }
}

/// When the next sweep has something to do on its own: the soonest reminder still waiting.
/// `None` when nothing waits or the reminders cannot be read, which is logged.
///
/// A held reminder is not counted. It joins its conversation when its message is found, which a
/// sync or a send brings about, and whoever runs the sweep sweeps again after those.
pub async fn next_due(store: &Store) -> Option<Timestamp> {
    let read = async {
        let mut read = store.read().await?;
        reminders(&mut read).await
    };
    read.await
        .or_log_default("the reminders could not be read")
        .into_iter()
        .filter_map(|summary| match summary.follow_up {
            FollowUp::Until { at, .. } => Some(at),
            FollowUp::Returned { .. } | FollowUp::Inactive => None,
        })
        .min()
}

/// The notifications a sweep's returned conversations raise: one each, naming the conversation.
pub fn notifications(returned: &[ThreadSummary]) -> Vec<Notification> {
    returned
        .iter()
        .map(|summary| Notification {
            account: summary.account.clone(),
            summary: "No reply yet".to_owned(),
            body: mail_domain::subject_or_none(&summary.subject).into_owned(),
            opens: Opens::Thread(summary.id),
            reply: false,
        })
        .collect()
}

/// Sweep, and say what came back through `notifier`. Returns what the sweep did.
pub async fn sweep_and_announce(
    store: &Store,
    notifier: Option<&dyn Notifier>,
    now: Timestamp,
) -> Result<Swept, CoreError> {
    let swept = sweep(store, now).await?;
    if let Some(notifier) = notifier {
        for notification in notifications(&swept.returned) {
            notifier.show(&notification);
        }
    }
    Ok(swept)
}

mod held;
#[cfg(test)]
mod tests;
