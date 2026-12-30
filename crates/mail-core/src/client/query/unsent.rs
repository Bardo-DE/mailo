//! The sends that have not gone and are still queued, read from the outbox, so that what a run
//! with no window left (`mailo watch`) says the same as one this window made.

use super::accounts_in;
use crate::client::{Changed, ClientError, Query, Watch};
use jiff::Timestamp;
use mail_domain::mime::{Alone, alone};
use mail_domain::{AccountId, DraftId, MessageId, OutboxId, ProtoOp, Retry, SendState, ThreadId};
use mail_logic::fetch::{REASON_AT_MOST, said};
use mail_logic::outbox::worth_saying;
use mail_logic::scope::Scope;
use mail_store::Read;
use mail_store::outbox::Entry;

/// One send that has not gone, and is worth saying ([`worth_saying`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldSend {
    pub id: OutboxId,
    pub account: AccountId,
    pub what: Held,
    /// What the server said, or why it could not be asked, as one line.
    pub why: Option<String>,
}

/// What it is that has not gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// A draft, with the conversation it answers, and how its last attempt failed when it says
    /// (an attempt under way does not).
    Draft {
        draft: DraftId,
        thread: Option<ThreadId>,
        failed: Option<Retry>,
    },
    /// An answer to an invitation, which has no draft.
    Answer { title: String },
    /// A proposed time for an invitation, which has no draft.
    Proposal { title: String },
    /// A redirect, which has no draft, `to` whom it goes.
    Redirect { to: String },
}

/// The sends of the accounts in a scope that have not gone, newest first. A read receipt is
/// never among them: that it did not leave is not worth a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsent(pub Scope);

impl Query for Unsent {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = Vec<HeldSend>;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::DRAFTS | Watch::OUTBOX | Watch::THREADS | Watch::ACCOUNTS)
    }

    async fn run(&self, read: &mut Read, now: Timestamp) -> Result<Self::Output, ClientError> {
        let accounts = accounts_in(read, &self.0).await?;
        let mut held = Vec::new();
        for entry in mail_store::outbox::failed_sends(read).await? {
            if !accounts.contains(&entry.account) {
                continue;
            }
            if let Some(what) = what_of(read, &entry, now).await? {
                held.push(HeldSend {
                    id: entry.id,
                    account: entry.account,
                    what,
                    why: entry
                        .last_error
                        .as_deref()
                        .and_then(|why| said(why, REASON_AT_MOST)),
                });
            }
        }
        Ok(held)
    }
}

/// What `entry` is, when it is worth saying.
async fn what_of(
    read: &mut Read,
    entry: &Entry,
    now: Timestamp,
) -> Result<Option<Held>, ClientError> {
    let ProtoOp::Submit {
        draft,
        raw,
        rcpt_to,
        ..
    } = &entry.op
    else {
        return Ok(None);
    };
    let long = worth_saying(entry.waits, entry.attempts, entry.next_attempt, now);
    if let Some(stored) = crate::read::draft(read, *draft).await? {
        if !long && !stored.state.not_sent() {
            return Ok(None);
        }
        let thread = match stored.in_reply_to {
            Some(answered) => mail_store::message::thread_of(read, answered).await?,
            None => None,
        };
        let failed = match stored.state {
            SendState::Failed { retry, .. } => Some(retry),
            _ => None,
        };
        return Ok(Some(Held::Draft {
            draft: *draft,
            thread,
            failed,
        }));
    }
    if !long {
        return Ok(None);
    }
    let bytes = crate::read::blob(read, raw).await?;
    Ok(alone(&bytes).map(|alone| match alone {
        Alone::Answer { title, .. } => Held::Answer { title },
        Alone::Proposal { title, .. } => Held::Proposal { title },
        Alone::Redirect => Held::Redirect {
            to: rcpt_to.join(", "),
        },
    }))
}

/// The answer to the invitation in a message, or the time proposed for it, that has not gone:
/// the newest of them, `None` when none is waiting after a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsentAnswer(pub MessageId);

impl Query for UnsentAnswer {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    type Output = Option<HeldSend>;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::OUTBOX | Watch::ACCOUNTS)
    }

    async fn run(&self, read: &mut Read, now: Timestamp) -> Result<Self::Output, ClientError> {
        let Some(message) = crate::read::message(read, self.0).await? else {
            return Ok(None);
        };
        let Some(asked) = message.rfc_message_id else {
            return Ok(None);
        };
        for entry in mail_store::outbox::failed_sends(read).await? {
            let ProtoOp::Submit { raw, .. } = &entry.op else {
                continue;
            };
            if entry.account != message.account
                || !worth_saying(entry.waits, entry.attempts, entry.next_attempt, now)
            {
                continue;
            }
            let bytes = crate::read::blob(read, raw).await?;
            let what = match alone(&bytes) {
                Some(Alone::Answer { title, to }) if to.as_ref() == Some(&asked) => {
                    Held::Answer { title }
                }
                Some(Alone::Proposal { title, to }) if to.as_ref() == Some(&asked) => {
                    Held::Proposal { title }
                }
                _ => continue,
            };
            return Ok(Some(HeldSend {
                id: entry.id,
                account: entry.account,
                what,
                why: entry
                    .last_error
                    .as_deref()
                    .and_then(|why| said(why, REASON_AT_MOST)),
            }));
        }
        Ok(None)
    }
}
