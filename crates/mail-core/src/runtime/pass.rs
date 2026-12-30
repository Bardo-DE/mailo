//! What every engine of an account shares: the report of a pass, how a wait ends, and the few
//! helpers that settle an outbox entry.
//!
//! An engine runs a pass and waits for the next; this is the vocabulary of them all, so that none
//! depends on another.

use crate::runtime::RuntimeError;
use crate::runtime::sending::{self, SentMail};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    FolderWork, MailboxRef, MessageId, OutboxId, Patch, ProtoOp, RemoteRef, Retry, SendState,
};
use mail_logic::contact::learn::Submission;
use mail_logic::dispatch::{Answered, Dispatch};
use mail_store::outbox::{Settle, Settled};
use mail_store::{Store, StoreError, contact, draft, folder, message, outbox, remote};

/// What ended a wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Woke {
    /// The server said something changed.
    Mail,
    /// The interval ran out, the server ended its IDLE without news, or the IDLE was held for
    /// [`IDLE_REARM`].
    Interval,
}

/// What the refusals a pass met ask of whoever runs it next: the one reading of a [`Retry`] that
/// the engine's report, the trouble a pass is told in and the link all share.
///
/// `Retry::Now` and `Retry::Fatal` are decided within the pass — reconnect, or give up on that
/// operation — and leave nothing for the caller to schedule, so they are not here.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    /// The server rejected the credential, on any account in this pass.
    ///
    /// Something has to *act* on it: a rejected password retried every five minutes is two
    /// hundred and eighty failed logins a day against the user's own mail server, which is how
    /// an account gets locked. A poll loop must stop on this and wait for the user, not back off
    /// and continue.
    pub reauth: bool,
    /// The desktop's account service no longer lets Mail use the account (`Retry::NeedsGrant`):
    /// stopped on as `reauth` is, and asked of the person as allowing, not signing in.
    pub grant: bool,
    /// The longest wait a server asked for during this pass, where one asked.
    ///
    /// A rate limit is the one refusal whose entire remedy is doing nothing, and hammering
    /// through it lengthens the lockout — so the number the server named (or the hour
    /// `Retry::After` supplies when it names none) has to outlive the pass that saw it. Kept
    /// apart from `reauth` because they call for opposite things: stop and ask the user, versus
    /// come back later unaided.
    pub hold: Option<std::time::Duration>,
}

impl Verdict {
    /// What `retries` ask, all together.
    pub fn of<'a>(retries: impl IntoIterator<Item = &'a Retry>) -> Self {
        let mut verdict = Self::default();
        for retry in retries {
            verdict.saw(retry);
        }
        verdict
    }

    /// Fold one operation's verdict in.
    pub fn saw(&mut self, retry: &Retry) {
        match retry {
            Retry::NeedsReauth => self.reauth = true,
            Retry::NeedsGrant => self.grant = true,
            // The longest wait anyone asked for. Ordinary backoffs land here too, at a minute or
            // so, and are absorbed by the caller's own interval; a rate limit is an hour and is
            // not. Both mean the same thing to a scheduler, so neither needs a special case.
            Retry::After(wait) => self.hold = Some(self.hold.map_or(*wait, |had| had.max(*wait))),
            Retry::Now | Retry::Fatal | Retry::Unanswered => {}
        }
    }

    /// Fold in the verdict of the pass that followed this one.
    pub fn absorb(&mut self, later: Verdict) {
        self.reauth |= later.reauth;
        self.grant |= later.grant;
        self.hold = match (self.hold, later.hold) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }

    /// What is asked, as the retries that ask it: the sign-in first, then the grant, then the
    /// wait.
    pub fn retries(&self) -> Vec<Retry> {
        let mut asked = Vec::new();
        if self.reauth {
            asked.push(Retry::NeedsReauth);
        }
        if self.grant {
            asked.push(Retry::NeedsGrant);
        }
        if let Some(wait) = self.hold {
            asked.push(Retry::After(wait));
        }
        asked
    }
}

/// What a sync pass did, for the caller to log or show.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub headers_fetched: usize,
    pub bodies_fetched: usize,
    /// Attachments a sync had left on the server, fetched by this pass because the account is
    /// kept offline in full ([`ImapEngine::fetch_remote_parts`]).
    pub parts_fetched: usize,
    pub outbox_settled: usize,
    /// Messages handed to the submission server and accepted.
    pub submitted: usize,
    /// Operations that failed in a way worth surfacing rather than retrying.
    pub needs_attention: Vec<String>,
    /// Still queued when the pass ended, waiting on a retry.
    ///
    /// Separate from `needs_attention` because it is not trouble: a refused connection backs off
    /// and tries again, and interrupting the user about it would train them to ignore the
    /// warnings that matter. But it is not *nothing* either — someone who has just run `send`
    /// and then `sync` will otherwise read "0 sent" as success and believe their mail has gone.
    pub still_queued: usize,
    /// What the refusals this pass met ask of whoever runs it next.
    pub verdict: Verdict,
    /// Messages this pass stored for the first time, in the order they were stored.
    ///
    /// Identities, not copies: by the time anyone reads this the same pass has applied the
    /// server's flags and may have fetched bodies, so what a caller wants to know about a message
    /// — is it still unread, is it still in the inbox — is the store's current answer, not the
    /// one the header fetch built. A message already held that arrives again (a remap, a body
    /// filling in, the same mail under a second UID) is not here: it did not *arrive*.
    pub arrived: Vec<MessageId>,
    /// Arrived messages a rule acted on, with the rules that did, in order.
    pub ruled: Vec<(MessageId, Vec<String>)>,
    /// Messages uploaded into a mailbox by this pass's outbox (`ProtoOp::Append`).
    pub appended: usize,
}

/// What entry `id` asks of the server now: its operation pointed at where its messages are, or
/// that it waits, is moot or is given up. The places of the messages it and the entries before it
/// act on are read in one snapshot.
pub async fn dispatched(
    reads: &mut impl mail_store::Reads,
    id: OutboxId,
) -> Result<Dispatch, StoreError> {
    let scope = outbox::dispatch_scope(reads, id).await?;
    let mut places = std::collections::HashMap::with_capacity(scope.len());
    for message in scope {
        places.insert(message, remote::place_of(reads, message).await?);
    }
    outbox::dispatch(reads, id, &outbox::places_of(&places)).await
}

/// Holds the folder `mailbox` is in when none is held ([`folder::hold`]), in a write of its own
/// taken only when it is missing.
pub async fn hold_folder(store: &Store, mailbox: &MailboxRef) -> Result<(), StoreError> {
    if mailbox.path == mail_domain::JMAP_ALL {
        return Ok(());
    }
    let mut read = store.read().await?;
    let held = folder::get(&mut read, &mailbox.account, &mailbox.path)
        .await?
        .is_some();
    drop(read);
    if held {
        return Ok(());
    }
    let mut write = store.write().await?;
    folder::hold(&mut write, &mailbox.account, &mailbox.path).await?;
    write.commit().await?;
    Ok(())
}

/// Records how an attempt of entry `id` ended, and does what its end also does: a submission's
/// draft is told where it got to, a confirmed entry's deletions are answered, its submission taught
/// to the address book and a deleted mailbox let go of; a refused one's undo is put back, whole
/// messages and drafts included. One transaction, so the entry and what follows from it go
/// together, and no draft says it is on its way with nothing left to send it.
pub async fn settle(
    store: &Store,
    account: &AccountId,
    id: OutboxId,
    how: Settle,
    now: Timestamp,
) -> Result<Settled, RuntimeError> {
    let mut write = store.write().await?;
    let settled = settle_in(&mut write, account, id, how, None, now).await?;
    write.commit().await?;
    Ok(settled)
}

/// [`settle`] of a submission the server accepted, keeping the copy of what was sent in the same
/// transaction: an app stopped between the two would leave the only copy nowhere.
pub(crate) async fn settle_sent(
    store: &Store,
    account: &AccountId,
    id: OutboxId,
    sent: &SentMail,
    now: Timestamp,
) -> Result<Settled, RuntimeError> {
    let mut write = store.write().await?;
    // Whatever became of the row, the message went.
    let kept = sending::keep_sent(&mut write, account, sent, now).await?;
    let settled = settle_in(&mut write, account, id, Settle::Ok, kept, now).await?;
    write.commit().await?;
    Ok(settled)
}

/// [`settle`] in the caller's transaction, `kept` being the copy of what was sent that is stored
/// here.
async fn settle_in(
    write: &mut mail_store::Write,
    account: &AccountId,
    id: OutboxId,
    how: Settle,
    kept: Option<MessageId>,
    now: Timestamp,
) -> Result<Settled, RuntimeError> {
    let submitted = outbox::get(write, id)
        .await?
        .and_then(|entry| match entry.op {
            ProtoOp::Submit { draft, .. } => Some(draft),
            _ => None,
        });
    let state = match &how {
        Settle::Ok => Some(SendState::Sent {
            at: now,
            message: kept,
        }),
        Settle::Failed { reason, retry } => Some(SendState::Failed {
            reason: reason.clone(),
            retry: retry.clone(),
        }),
        Settle::InPart { .. } => None,
    };
    if let Settle::Failed {
        retry: Retry::Fatal | Retry::Unanswered,
        ..
    } = &how
    {
        keep_refused_copy(write, account, id, now).await?;
    }
    let settled = outbox::settle(write, id, how, now).await?;
    match &settled {
        Settled::Done(op) => {
            remote::settle(write, account, id, Answered::Done).await?;
            confirmed(write, account, op, now).await?;
        }
        Settled::Undone(undone) => {
            let restore = Patch {
                id: mail_domain::ChangeId::generate(),
                changes: undone.left.clone(),
            };
            crate::write::apply(write, account, &restore, now).await?;
        }
        Settled::Gone | Settled::Superseded | Settled::Retrying { .. } | Settled::Parked { .. } => {
        }
    }
    // A send taken back while it was being refused is the person's draft again, not a failed one.
    let taken_back =
        settled == Settled::Superseded && matches!(state, Some(SendState::Failed { .. }));
    // A redirect or a receipt is queued under a draft that is not kept.
    if let (Some(draft), Some(state)) = (submitted, state)
        && !taken_back
        && draft::get(write, draft).await?.is_some()
    {
        draft::set_state(write, draft, &state, now).await?;
    }
    Ok(settled)
}

/// Keeps here, in Sent, the copy that entry `id` was to upload, when that is what it is and it is
/// about to be given up: its bytes go with the entry.
async fn keep_refused_copy(
    write: &mut mail_store::Write,
    account: &AccountId,
    id: OutboxId,
    now: Timestamp,
) -> Result<(), RuntimeError> {
    let Some(entry) = outbox::get(write, id).await? else {
        return Ok(());
    };
    let ProtoOp::Append { raw, date, .. } = entry.op else {
        return Ok(());
    };
    if entry.superseded || !outbox::is_sent_copy(write, id).await? {
        return Ok(());
    }
    // One that cannot be read must not hold the entry's settling back for good: it goes, and its
    // notice does not say a copy was kept ([`mail_store::not_done`]).
    let Some(copy) = mail_store::blob::readable(write, &raw).await? else {
        return Ok(());
    };
    crate::runtime::assemble::sent(write, account.clone(), copy, date.unwrap_or(now)).await?;
    Ok(())
}

/// What the server's confirmation of `op` also does here.
async fn confirmed(
    write: &mut mail_store::Write,
    account: &AccountId,
    op: &ProtoOp,
    now: Timestamp,
) -> Result<(), StoreError> {
    match op {
        // A deleted mailbox's addresses are let go of only once the server agrees.
        ProtoOp::Folder(FolderWork::Delete { path, .. }) => {
            let orphans = remote::drop_folder(write, account, path).await?;
            message::delete(write, &orphans).await?;
            folder::remove(write, account, path).await?;
        }
        // Sent: its recipients were written to, whatever else happens to the copy. A draft gone
        // since it was sent has nothing more to teach.
        ProtoOp::Submit {
            draft,
            mail_from,
            rcpt_to,
            ..
        } => {
            let held = draft::get(write, *draft).await?;
            let submission = held.as_ref().map(|held| Submission {
                to: &held.to,
                cc: &held.cc,
                bcc: &held.bcc,
                subject: &held.subject,
            });
            contact::learn_submission(write, account, submission, mail_from, rcpt_to, now).await?;
        }
        _ => {}
    }
    Ok(())
}

/// Refuse queued entry `id`, given up because a message it names was never found
/// ([`Dispatch::Lost`]): settled as [`Retry::Fatal`], so
/// its undo puts back what the server has, and said, so the person whose change it was is told it
/// did not happen.
pub async fn given_up(
    store: &Store,
    account: &AccountId,
    id: OutboxId,
    reason: String,
    now: Timestamp,
    report: &mut SyncReport,
) -> Result<(), RuntimeError> {
    let retry = Retry::Fatal;
    report.saw(&retry);
    report.needs_attention.push(reason.clone());
    settle(store, account, id, Settle::Failed { reason, retry }, now).await?;
    Ok(())
}

/// The messages a patch stored for the first time.
///
/// Only meaningful for the patch of a header fetch: that path upserts a message only when its
/// key is new, since a header carries no body to fill in. A body fetch's patch upserts messages
/// already held, and must not be read with this.
pub fn first_stored(patch: &mail_domain::Patch) -> impl Iterator<Item = MessageId> + '_ {
    patch.changes.iter().filter_map(|change| match change {
        mail_domain::Change::MessageUpsert(message) => Some(message.id),
        _ => None,
    })
}

impl SyncReport {
    /// Keep what an ingest that stopped part-way had already committed, and say the rest did not
    /// follow. True when `error` was such a stop: the pass then ends with what it has, so the
    /// messages that did arrive still meet the rules and the notifications, and the next pass
    /// writes the rest.
    pub fn stopped_by(&mut self, error: &RuntimeError) -> bool {
        let RuntimeError::Ingest(error) = error else {
            return false;
        };
        self.arrived.extend(first_stored(&error.written.patch));
        self.needs_attention.push(error.to_string());
        true
    }

    /// Say that `count` messages of `mailbox` arrived and could not be read as messages. They
    /// were skipped, and the pass's cursor has moved past them, so nothing will fetch them
    /// again: the person is told rather than left with mail that silently never came.
    pub fn unreadable(&mut self, mailbox: &MailboxRef, count: usize) {
        if count > 0 {
            self.needs_attention.push(format!(
                "{count} message(s) in {} could not be read and were skipped",
                mailbox.path
            ));
        }
    }

    /// Fold in the pass that followed this one, for a drain that queued work for itself.
    /// What is still queued is the later pass's word, since it saw the queue last.
    pub fn absorb(&mut self, later: SyncReport) {
        self.outbox_settled += later.outbox_settled;
        self.submitted += later.submitted;
        self.appended += later.appended;
        self.needs_attention.extend(later.needs_attention);
        self.still_queued = later.still_queued;
        self.verdict.absorb(later.verdict);
    }

    /// Fold one operation's verdict into the pass: the several sites that see a `Retry` cannot
    /// disagree about which ones matter.
    pub fn saw(&mut self, retry: &Retry) {
        self.verdict.saw(retry);
    }
}

/// Keep the sizes a survey gave for messages whose headers are now held, so `larger:` and
/// `smaller:` find a message by the size the server says before its body is fetched. A size
/// of 0 is the survey not knowing (POP3 without `LIST`, a server that left it out), not an
/// empty message, and is not kept.
pub async fn keep_server_sizes(
    store: &Store,
    account: &AccountId,
    sizes: Vec<(RemoteRef, u64)>,
) -> Result<(), RuntimeError> {
    let known: std::collections::HashMap<RemoteRef, u64> = sizes
        .into_iter()
        .filter(|(_, size)| *size > 0 && *size != u64::MAX)
        .collect();
    if known.is_empty() {
        return Ok(());
    }
    let remotes: Vec<RemoteRef> = known.keys().cloned().collect();
    let mut write = store.write().await?;
    let sized: Vec<(mail_domain::MessageId, u64)> = remote::held_at(&mut write, account, &remotes)
        .await?
        .into_iter()
        .filter_map(|(remote, message)| known.get(&remote).map(|size| (message, *size)))
        .collect();
    message::hold_server_sizes(&mut write, &sized).await?;
    write.commit().await?;
    Ok(())
}

/// How much of an account a pass looks at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    /// New mail, and whatever else is due by its own interval: the timers' and the pushes'.
    #[default]
    Due,
    /// Everything now, marks and deletions made elsewhere and the folder list too: a person
    /// asked, and expects to see what they just did on another device.
    Everything,
}
