//! The engines that run an account: sync passes over IMAP and POP3, the outbox, and the
//! [`schedule`]r that decides when each of them runs.
//!
//! They call the protocol drivers of `mail_core::runtime` (`fetch`, `graph`, `jmap`, `sieve`, ...) and
//! are called by the rest of this crate; no driver calls an engine, which is why the drivers are
//! a crate under `mail-core` and not a module in it. What a driver and an engine both speak of
//! (the report of a pass, how a wait ends) lives in `crate::runtime::pass`.
//!
//! One account's worth of work: sync passes, and draining the outbox.
//!
//! One generic parameter, not five. `Store` and `Secrets` are process-wide singletons — one
//! SQLite file with one writer, one keyring — so making them type parameters would
//! misrepresent ownership. Time is an argument
//! rather than a `Clock` trait (`CONTRIBUTING.md`, "Time").

pub use crate::backend::socket::Dial;
use crate::backend::socket::Imap;
use crate::backend::{Letter, Submit};
use tokio_util::sync::CancellationToken;

use crate::net::time::Clock;
use crate::runtime::courier::{Courier, PartBudget};
use crate::runtime::error::Logged;
use crate::runtime::pass::{OUTBOX_LOOK, dispatched, given_up, note_state, settle};
use crate::runtime::sending::{self, Login, Outcome, SentCopy, Then};
use crate::runtime::wanted::Wanted;
use crate::runtime::{RuntimeError, SyncReport};
use crate::secrets::tokens::{Stored, TokenSource};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    AccountCaps, AccountPlan, BlobHash, MailboxRef, MailboxRole, MessageId, ProtoOp, RemoteRef,
    Retry, SendState, SyncCursor, SystemFlag, WatchMode,
};
use mail_logic::dispatch::Dispatch;
use mail_proto::{Backend, Moved, ProtoOutcome};
use mail_store::outbox::{Entry as OutboxEntry, Settle};
use mail_store::{Store, StoreError, account, draft, folder, outbox, remote};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

mod partial;
mod quota;
pub mod schedule;
mod search;
mod split;
pub(crate) mod wait;

/// How often each part of a sync runs.
///
/// Three intervals, not one, because a sync pass is three different questions and only the
/// first has a push signal. Gmail's IDLE reports new mail and **nothing else** — no flag
/// changes — and Gmail has no QRESYNC, so a client that only watches never learns that a
/// message was read, starred or deleted somewhere else. That is not an edge case; it is every
/// user with a phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cadence {
    /// New mail: IDLE where offered, otherwise this interval.
    pub watch: Duration,
    /// Flag changes: a `CHANGEDSINCE` sweep where CONDSTORE is usable, else a full flag fetch.
    pub flags: Duration,
    /// Disappearances: the full address list, diffed against `remote_map`.
    pub expunges: Duration,
    /// How often a waiting watch looks in the outbox for a send that has come due.
    ///
    /// Local and cheap — one indexed query, no network — and the bound on how late a send
    /// scheduled by *another* process leaves: the watch only knows the times that were queued
    /// when it began waiting, and this is how it notices the rest.
    pub outbox: Duration,
}

impl Default for Cadence {
    fn default() -> Self {
        Self {
            watch: Duration::from_secs(300),
            // Often enough that reading mail on a phone shows up within a couple of minutes.
            flags: Duration::from_secs(120),
            // Rarely: it is the most expensive of the three, and a message deleted elsewhere
            // lingering for a few minutes costs the user nothing.
            expunges: Duration::from_secs(900),
            outbox: OUTBOX_LOOK,
        }
    }
}

/// Drives one account.
pub struct AccountEngine<B: Backend> {
    courier: Courier,
    /// The incoming server.
    server: Imap<B>,
    /// What the server was last seen to support, before what the person chose is laid over it.
    believed: AccountCaps,
    secrets: crate::secrets::Vault,
    cadence: Cadence,
    /// The `/me` [`Outgoing::Graph`] sends through. Graph's own, except under test.
    graph_me: String,
    /// Keeps an OAuth account's tokens fresh between and within passes. `None` for a password
    /// account, and for an engine nobody gave one — which then signs in with what it was built
    /// with, as every engine did before a watch had to outlive an access token.
    tokens: Option<Arc<dyn TokenSource>>,
    /// The mailboxes synced in full since the last drain: the folders a message the server moved
    /// without saying where has been looked for, counted when the drain begins
    /// ([`remote::unplaced::pass`](mail_store::remote::unplaced::pass)).
    synced: Vec<String>,
    /// What the account sends through, from the first message of a drain until its end.
    outgoing: Option<Arc<dyn Submit>>,
    /// The mailboxes besides the one watched that a watch also hears of through `NOTIFY`
    /// ([`AccountEngine::with_also`]).
    also: Vec<MailboxRef>,
    /// Whether the server answers `NOTIFY`, as far as a watch has found out.
    notify: Notify,
    /// What time it is and how a wait is timed: the program's, or a test's paused one.
    clock: Clock,
}

/// Whether the server has `NOTIFY` (RFC 5465), as far as a watch with other mailboxes to hear of
/// has found out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notify {
    /// No watch has asked, or none with another mailbox to name.
    Unasked,
    /// A watch named other mailboxes and the server took them.
    Works,
    /// The server has no `NOTIFY`: those mailboxes are for the caller to watch another way.
    Absent,
}

impl<B: Backend + Send> AccountEngine<B> {
    pub fn new(
        account: AccountId,
        plan: AccountPlan,
        backend: B,
        store: Arc<Store>,
        secrets: crate::secrets::Vault,
    ) -> Self {
        let believed = backend.caps().clone();
        Self {
            server: Imap::new(account.clone(), plan.incoming.server().cloned(), backend),
            courier: Courier {
                mailbox: MailboxRef {
                    account: account.clone(),
                    path: "INBOX".to_owned(),
                },
                account,
                store,
                wanted: Wanted::default(),
                login: Login::Apart,
                caps: Some(believed.clone()),
                listed: None,
                sizes: HashMap::new(),
                since: None,
                plan,
            },
            believed,
            secrets,
            cadence: Cadence::default(),
            graph_me: mail_domain::providers::graph().me.as_str().to_owned(),
            tokens: None,
            synced: Vec::new(),
            outgoing: None,
            also: Vec::new(),
            notify: Notify::Unasked,
            clock: Clock::system(),
        }
    }

    /// Fetch bodies in the order `wanted` says, and leave out what it says the window is fetching
    /// itself. An engine without it fetches in the ordinary order.
    pub fn with_wanted(mut self, wanted: Wanted) -> Self {
        self.courier.wanted = wanted;
        self
    }

    /// The store this engine keeps the account in.
    pub fn store(&self) -> &Store {
        &self.courier.store
    }

    /// The addresses the store holds `message` at.
    async fn addresses_of(&self, message: MessageId) -> Result<Vec<RemoteRef>, StoreError> {
        let mut read = self.courier.store.read().await?;
        remote::addresses_of(&mut read, message).await
    }

    /// The folders the store holds for this account.
    async fn folders_listed(&self) -> Result<Vec<mail_store::folder::StoredFolder>, StoreError> {
        let mut read = self.courier.store.read().await?;
        folder::list(&mut read, &self.courier.account).await
    }

    /// The bytes of the blob `hash`.
    async fn blob(&self, hash: BlobHash) -> Result<Vec<u8>, StoreError> {
        let mut read = self.courier.store.read().await?;
        mail_store::blob::get(&mut read, &hash)
            .await?
            .ok_or(StoreError::NotFound { what: "blob" })
    }

    /// What the server is believed to support.
    pub fn caps(&self) -> &AccountCaps {
        self.courier.caps.as_ref().unwrap_or(&self.believed) // before the store has any
    }

    /// Whether the incoming server can be reached, checked once before a pass, on a connection the
    /// pass then goes on.
    pub async fn reachable(&mut self) -> Result<(), RuntimeError> {
        Ok(self.server.reach().await?)
    }

    /// Renew the account's access tokens as they near expiry, and once after a refusal.
    ///
    /// The backend's session factory must read its credential from the source's `Held` cell, or
    /// the renewed token never reaches a connection.
    pub fn with_tokens(mut self, tokens: Arc<dyn TokenSource>) -> Self {
        self.server.set_tokens(tokens.clone());
        self.tokens = Some(tokens);
        self
    }

    /// Hear of these mailboxes on the watch's own connection too, where the server has `NOTIFY`.
    ///
    /// Where it has not, the first watch finds out ([`AccountEngine::notifies`]) and these are
    /// for the caller to watch on connections of their own.
    #[must_use]
    pub fn with_also(mut self, also: Vec<MailboxRef>) -> Self {
        self.also = also;
        self
    }

    /// Whether the server has `NOTIFY`, as far as a watch has found out.
    pub fn notifies(&self) -> Notify {
        self.notify
    }

    /// Send [`Outgoing::Graph`] mail somewhere other than Graph: a test's own listener.
    pub fn with_graph_at(mut self, me: impl Into<String>) -> Self {
        self.graph_me = me.into();
        self
    }

    /// Fetch bodies in a body pass only for messages dated at `since` or later: an account
    /// downloaded only so far back. What the window shows or opens is fetched whatever its age.
    pub fn downloading_since(mut self, since: Option<Timestamp>) -> Self {
        self.courier.since = since;
        self
    }

    /// Tell the time and time every wait by `clock`: a test's paused one, in place of the wall's.
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.server.set_clock(clock.clone());
        self.clock = clock;
        self
    }

    /// Override the default intervals.
    pub fn with_cadence(mut self, cadence: Cadence) -> Self {
        self.cadence = cadence;
        self
    }

    /// Open every connection to the incoming server with `dial` instead of a socket: a test's
    /// server in memory (`crate::net::testing::memory_transport`), which a paused clock can be
    /// run against where a loopback socket cannot.
    pub fn with_dial(mut self, dial: Dial) -> Self {
        self.server.set_dial(dial);
        self
    }

    /// Run one operation on the incoming server ([`Imap::run`]), with the bytes it uploads: a
    /// blob's, or a draft's as it stands now, so what waited sends the latest. A draft with
    /// nothing to put there any more is done with.
    async fn run(
        &mut self,
        op: ProtoOp,
        cancel: &CancellationToken,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let upload = match &op {
            ProtoOp::Append { raw, .. } => Some(self.blob(*raw).await?),
            ProtoOp::KeepDraft { draft, .. } => {
                let mut read = self.courier.store.read().await?;
                let copy = crate::runtime::server_drafts::copy(&mut read, *draft).await?;
                drop(read);
                match copy {
                    Some(bytes) => Some(bytes),
                    None => return Ok(ProtoOutcome::Applied),
                }
            }
            _ => None,
        };
        let outcome = self.server.run(op, upload, cancel).await?;
        if let ProtoOutcome::Caps(caps) | ProtoOutcome::Folders { caps, .. } = &outcome {
            self.believed = (**caps).clone();
        }
        Ok(outcome)
    }

    /// [`Self::run`], once per IMAP mailbox the operation's messages are in
    /// ([`split::per_mailbox`]). A submission's `Date` is set to `leaving` on the way out.
    ///
    /// Where a split one is interrupted, what already went out stays out and is recorded: a
    /// move's new addresses are kept as each part answers, so the retry of the whole, addressed
    /// again when it is sent, finds those messages where they now are, and a flag set twice is
    /// the same flag. `progress` is left saying which parts the server answered and which it did
    /// not, so a refusal undoes only the rest; it stays empty for one part.
    async fn run_per_mailbox(
        &mut self,
        op: ProtoOp,
        cancel: &CancellationToken,
        leaving: Option<Timestamp>,
        progress: &mut partial::Progress,
    ) -> Result<ProtoOutcome, RuntimeError> {
        if let ProtoOp::Submit {
            raw,
            mail_from,
            rcpt_to,
            delivery,
            ..
        } = op
        {
            let raw = self.leaving_bytes(raw, leaving).await?;
            let letter = Letter {
                raw,
                mail_from,
                rcpt_to,
                delivery,
            };
            return self.submit(letter, cancel).await;
        }
        let mut parts = split::per_mailbox(op);
        if parts.len() == 1 {
            let op = parts.pop().expect("one part");
            return self.run(op, cancel).await;
        }
        let mut parts = parts.into_iter();
        while let Some(part) = parts.next() {
            let into = mail_proto::backend::imap::move_target(self.caps(), &part);
            match self.run(part.clone(), cancel).await {
                Ok(outcome) => {
                    // Answered, whatever recording where it went says next.
                    progress.answered.push(part);
                    match outcome {
                        ProtoOutcome::Moved(moved) => self.moved(&moved, into.as_deref()).await?,
                        ProtoOutcome::Copied(copied) => self.copied(&copied).await?,
                        _ => {}
                    }
                }
                Err(e) => {
                    progress.left.push(part);
                    progress.left.extend(parts);
                    return Err(e);
                }
            }
        }
        Ok(ProtoOutcome::Applied)
    }

    /// What this account sends through ([`sending::through`]).
    fn sender(&mut self) -> Result<Arc<dyn Submit>, RuntimeError> {
        if let Some(outgoing) = &self.outgoing {
            return Ok(outgoing.clone());
        }
        let tokens = self.tokens.clone().unwrap_or_else(|| {
            Arc::new(Stored::new(
                self.courier.account.clone(),
                &self.courier.plan,
                self.secrets.clone(),
            ))
        });
        let outgoing = sending::through(
            &self.courier.plan,
            tokens,
            self.clock.clone(),
            &self.graph_me,
        )?;
        Ok(self.outgoing.insert(outgoing).clone())
    }

    /// Submit one composed message, on what the last submission of this drain went through.
    async fn submit(
        &mut self,
        letter: Letter,
        cancel: &CancellationToken,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let outgoing = self.sender()?;
        let resent = email_headers::date::is_resent(&letter.raw);
        let sent = outgoing.submit(letter, cancel).await;
        // Before the outcome is looked at, so a message the server refused for its size still
        // leaves the size it takes written down for the next one composed.
        let limit = outgoing.takes().await;
        sending::keep_limit(&self.courier.store, &self.courier.account, &limit).await;
        sent.map(|remote| ProtoOutcome::Submitted { remote })
            .map_err(|e| sending::redirect_refused(e.into(), resent))
    }

    /// Close the connection to the incoming server the last operation finished on, saying
    /// `LOGOUT` where the backend has words for it, and keep none: for the end of a pass, so a
    /// connection is not held open with nothing to do until the next pass finds it stale.
    pub async fn let_go(&mut self) {
        self.server.let_go().await;
    }

    /// The bytes a submission hands the server: frozen when the user pressed send, so a draft
    /// edited while the outbox was backed off does not change what goes out, and dated `leaving`.
    /// One place, so the copy [`Self::keep_sent`] keeps is the message that went.
    async fn leaving_bytes(
        &self,
        raw: BlobHash,
        leaving: Option<Timestamp>,
    ) -> Result<Vec<u8>, RuntimeError> {
        let frozen = self.blob(raw).await?;
        Ok(match leaving {
            Some(at) => email_headers::date::replace(&frozen, crate::runtime::crypto::instant(at)),
            None => frozen,
        })
    }

    /// Who files the copy of a message this account submits ([`sending::sent_copy`]).
    fn sent_copy(&self) -> SentCopy {
        sending::sent_copy(&self.courier.plan, self.folder_for(MailboxRole::Sent))
    }

    /// Keep what was just submitted as `raw`, dated `at` ([`sending::keep_sent`]).
    async fn keep_sent(
        &self,
        how: &SentCopy,
        raw: BlobHash,
        rcpt_to: &[String],
        at: Timestamp,
    ) -> Result<Option<MessageId>, RuntimeError> {
        let sent = self.leaving_bytes(raw, Some(at)).await?;
        sending::keep_sent(
            &self.courier.store,
            &self.courier.account,
            how,
            &sent,
            rcpt_to,
            at,
        )
        .await
    }

    /// Drain the outbox, in insertion order, stopping at the first entry not yet due.
    ///
    /// Insertion order is load-bearing: two operations on one thread must reach the server in
    /// the order the user performed them, or the result is whichever won the race.
    ///
    /// Each entry is addressed as it is reached ([`Store::outbox_dispatch`]), after every move
    /// before it in this drain has told the store where its messages went. One whose message
    /// has no address is left queued, untried, and goes in a later pass: a pass syncs before it
    /// drains, and that sync is what finds a message a server moved without saying where.
    ///
    /// Not for ever. A drain after syncs first counts them against every message still waiting
    /// to be found ([`Store::unplaced_pass`]); once the syncs that should have found one have
    /// not, an operation on it is refused, its local change undone, and the reason said
    /// A drain with no sync before it, such as `mailo`'s upload, counts nothing.
    ///
    /// Every submission in it goes on one connection to the submission server, signed in once,
    /// which the drain closes as it ends.
    pub async fn drain_outbox(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        let drained = self.drain_passes(cancel, now).await;
        if let Some(outgoing) = self.outgoing.take() {
            outgoing.finish().await;
        }
        drained
    }

    /// [`Self::drain_outbox`], until no pass queues another.
    async fn drain_passes(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        let (mut report, mut again) = self.drain_pass(cancel, now).await?;
        // A copy queued by a submission goes in the same call, unless something failed: the Sent
        // copy of a message is not left waiting for the next pass, nor its draft in Drafts.
        while again {
            let (later, more) = self.drain_pass(cancel, now).await?;
            report.absorb(later);
            again = more;
        }
        Ok(report)
    }

    /// One walk through what is due. The flag says a submission in it queued an upload of its
    /// sent copy, or the removal of its draft's copy, and nothing stopped the walk, so another is
    /// worth making at once.
    async fn drain_pass(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(SyncReport, bool), RuntimeError> {
        let mut report = SyncReport::default();
        let mut copy_queued = false;
        let mut halted = false;
        let synced = std::mem::take(&mut self.synced);
        if !synced.is_empty() {
            let mut write = self.courier.store.write().await?;
            remote::unplaced::pass(&mut write, &self.courier.account, &synced).await?;
            write.commit().await?;
        }
        let due = {
            let mut read = self.courier.store.read().await?;
            outbox::due(&mut read, &self.courier.account, now).await?
        };
        for entry in due {
            let id = entry.id;
            let Some(entry) = self.addressed(entry, now, &mut report).await? else {
                continue;
            };
            // Where a move files its messages, for a server that does not say where they went.
            let into = mail_proto::backend::imap::move_target(self.caps(), &entry.op);
            // Noted before the op is consumed. A submission also has a draft whose visible
            // state must follow what happened on the wire; nothing else in the outbox does.
            let draft = match &entry.op {
                ProtoOp::Submit { draft, .. } => Some(*draft),
                _ => None,
            };
            // What the settlement reads, since the operation is consumed by the attempt.
            let attempted = entry.op.clone();
            // What a submission sent, and to whom, for the account that files its own copy of it.
            let copy = self.sent_copy();
            let mut submitted = match &entry.op {
                ProtoOp::Submit { raw, rcpt_to, .. } if copy != SentCopy::Server => {
                    Some((*raw, rcpt_to.clone()))
                }
                _ => None,
            };
            let mut upload = match &entry.op {
                ProtoOp::Append {
                    mailbox,
                    flags,
                    raw,
                    ..
                } => Some((mailbox.clone(), flags.clone(), *raw)),
                _ => None,
            };
            if let Some(draft) = draft {
                // From here it is on its way and can no longer be taken back: `unsend` refuses a
                // draft that says so. Nothing set this before, so a send could be "cancelled"
                // while the server was already accepting it.
                self.mark_draft(draft, SendState::Sending, now).await;
            }
            // Whose each address is before anything goes, for an operation sent in parts: a
            // refusal after a part that moved its messages must still tell whose they were.
            let held = if split::per_mailbox(entry.op.clone()).len() > 1 {
                let mut read = self.courier.store.read().await?;
                partial::held(&mut read, &entry.messages).await?
            } else {
                Vec::new()
            };
            let mut progress = partial::Progress::default();
            // Stamped with the same instant the draft records as `Sent { at }`, so the two agree.
            let attempt = self
                .run_per_mailbox(entry.op, cancel, draft.map(|_| now), &mut progress)
                .await;
            let mut accepted = None;
            let settled = match attempt {
                Ok(outcome) => {
                    // Before the settle, so the next entry, addressed as it is reached, finds
                    // the message where the move put it.
                    match &outcome {
                        ProtoOutcome::Moved(moved) => self.moved(moved, into.as_deref()).await?,
                        // Before the settle too: the copy stops being listed by the queued entry
                        // as it settles, and from then on by the address the server gave it.
                        ProtoOutcome::Copied(copied) => self.copied(copied).await?,
                        _ => {}
                    }
                    accepted = Some(outcome);
                    sending::settle(&attempted, Login::Apart, Outcome::Accepted, now)
                }
                Err(RuntimeError::Cancelled) => return Ok((report, false)),
                Err(e) => {
                    // Refused after part of it was done: only the rest is undone.
                    let done = partial::done(&held, &progress, into.as_deref());
                    let said = partial::said(&progress, into.as_deref(), &e);
                    sending::settle(
                        &attempted,
                        Login::Apart,
                        Outcome::Refused {
                            error: &e,
                            done,
                            said,
                        },
                        now,
                    )
                }
            };
            if let Some(heard) = &settled.heard {
                report.saw(heard);
            }
            report.needs_attention.extend(settled.notes.iter().cloned());
            let mut kept = None;
            for step in &settled.then {
                match step {
                    Then::SettleRow(row) => {
                        settle(
                            &self.courier.store,
                            &self.courier.account,
                            id,
                            row.clone(),
                            now,
                        )
                        .await?;
                    }
                    Then::KeepUpload => {
                        if let (Some(upload), Some(ProtoOutcome::Appended { remote })) =
                            (upload.take(), accepted.take())
                        {
                            report.appended += 1;
                            // The upload happened whatever this says. Failing the drain over the
                            // local copy would report as lost a message the server now holds.
                            if let Err(e) = self.keep_appended(upload, remote, now).await {
                                report.needs_attention.push(format!(
                                    "uploaded, but not kept here until the next sync: {e}"
                                ));
                            }
                        }
                    }
                    Then::KeepSentCopy => {
                        // SMTP reports that the message was accepted, not where a copy was
                        // filed. Gmail files it in Sent itself and a sync finds it there, so
                        // `message: None` until then, and so for a copy this client uploads.
                        // A POP3 account has no Sent folder at all: the copy is kept here,
                        // now, or nowhere.
                        kept = match submitted.take() {
                            Some((raw, rcpt_to)) => {
                                match self.keep_sent(&copy, raw, &rcpt_to, now).await {
                                    Ok(kept) => kept,
                                    // Sent whatever this says: failing the drain over the copy
                                    // would report as unsent a message the server accepted.
                                    Err(e) => {
                                        report
                                            .needs_attention
                                            .push(format!("sent, but no copy kept in Sent: {e}"));
                                        None
                                    }
                                }
                            }
                            None => None,
                        };
                        copy_queued |= matches!(copy, SentCopy::Upload(_));
                    }
                    Then::Mark(draft, mark) => {
                        self.mark_draft(*draft, mark.clone().state(kept), now).await;
                    }
                    Then::DropDraftCopies(draft) => {
                        // Sent, so its copy in Drafts on the server goes, in this drain as the
                        // Sent copy does. Sent whatever becomes of that, as above.
                        match self.drop_draft_copies(*draft, now).await {
                            Ok(queued) => copy_queued |= queued,
                            Err(e) => report.needs_attention.push(format!(
                                "sent, but its draft may still be in Drafts on the server: {e}"
                            )),
                        }
                    }
                }
            }
            report.submitted += usize::from(settled.submitted);
            report.outbox_settled += usize::from(settled.settled);
            if settled.halt {
                // Stop at the first failure rather than racing ahead: a later operation on
                // the same thread would otherwise overtake the one that just failed.
                halted = true;
                break;
            }
        }
        // Whatever is left, however it got there: a failure that backed off, or an entry whose
        // turn had not come. Counted after the loop rather than inside it, so a `break` on the
        // first failure does not undercount the rest.
        let queued = async {
            let mut read = self.courier.store.read().await?;
            outbox::due(
                &mut read,
                &self.courier.account,
                now + jiff::SignedDuration::from_hours(24 * 365),
            )
            .await
        }
        .await;
        report.still_queued = queued
            .map(|due| due.len())
            .or_log_default("the entries still queued could not be counted");
        Ok((report, copy_queued && !halted))
    }

    /// `entry` pointed at where its messages are now, or `None` when there is nothing to send it
    /// yet: it is waiting for a sync to find a message, and stays queued as it is, or there was
    /// nothing left for it to say and it has been settled, or it has waited through the syncs
    /// that should have found its message and has been refused, and `report` says why.
    async fn addressed(
        &self,
        entry: OutboxEntry,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<Option<OutboxEntry>, RuntimeError> {
        let dispatched = {
            let mut read = self.courier.store.read().await?;
            dispatched(&mut read, entry.id).await?
        };
        match dispatched {
            Dispatch::Send(op) => Ok(Some(OutboxEntry { op, ..entry })),
            Dispatch::Wait => Ok(None),
            Dispatch::Moot => {
                settle(
                    &self.courier.store,
                    &self.courier.account,
                    entry.id,
                    Settle::Ok,
                    now,
                )
                .await?;
                Ok(None)
            }
            Dispatch::Lost(reason) => {
                // A move leaves alone what is already where it was taking it.
                let target = mail_proto::backend::imap::move_target(self.caps(), &entry.op);
                let done = match &target {
                    Some(folder) => {
                        let mut read = self.courier.store.read().await?;
                        partial::already_there(&mut read, &entry.messages, folder).await?
                    }
                    None => Vec::new(),
                };
                match target.filter(|_| !done.is_empty()) {
                    Some(folder) => {
                        let retry = Retry::Fatal;
                        report.saw(&retry);
                        report.needs_attention.push(format!(
                            "{reason} Of its messages, {} already in {folder} are left there.",
                            done.len()
                        ));
                        settle(
                            &self.courier.store,
                            &self.courier.account,
                            entry.id,
                            Settle::InPart { done },
                            now,
                        )
                        .await?;
                    }
                    None => {
                        given_up(
                            &self.courier.store,
                            &self.courier.account,
                            entry.id,
                            reason,
                            now,
                            report,
                        )
                        .await?;
                    }
                }
                Ok(None)
            }
        }
    }

    /// Record where a move put each message: its new address where the server said, and none
    /// where it did not, so what follows it waits for the sync rather than go to the old one.
    /// `into` is the folder it was moved into, whose syncs are the ones to find it.
    async fn moved(&self, moved: &[Moved], into: Option<&str>) -> Result<(), RuntimeError> {
        let mut write = self.courier.store.write().await?;
        for one in moved {
            match &one.to {
                Some(to) => {
                    remote::remap(&mut write, &self.courier.account, &one.from, to).await?;
                }
                None => remote::unmap(&mut write, &self.courier.account, &one.from, into).await?,
            }
        }
        write.commit().await?;
        Ok(())
    }

    /// Keep the address each copy was given, beside the message it is a copy of. A copy whose
    /// address the server did not say is found by the next sync of its folder, by identity.
    async fn copied(&self, copied: &[Moved]) -> Result<(), RuntimeError> {
        let mut write = self.courier.store.write().await?;
        for one in copied {
            if let Some(to) = &one.to {
                remote::copied(&mut write, &self.courier.account, &one.from, to).await?;
            }
        }
        write.commit().await?;
        Ok(())
    }

    /// Keep a message this client just uploaded, so it is here before any sync fetches it.
    ///
    /// At the address the server gave it where it gave one (`APPENDUID`); the next sync then
    /// finds that UID already mapped and fetches nothing. Where it gave none the message is kept
    /// with no address, by identity, and the sync that finds it on the server maps it rather
    /// than storing it twice. Either way re-importing the same file finds it already held and
    /// uploads nothing.
    async fn keep_appended(
        &self,
        (mailbox, flags, raw): (MailboxRef, Vec<SystemFlag>, mail_domain::BlobHash),
        remote: Option<RemoteRef>,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let bytes = self.blob(raw).await?;
        let role = self.courier.filed(&mailbox);
        match remote {
            Some(remote) => {
                crate::runtime::assemble::appended(
                    &self.courier.store,
                    self.courier.account.clone(),
                    crate::runtime::assemble::Destination { mailbox, role },
                    remote,
                    bytes,
                    &flags,
                    now,
                )
                .await?;
            }
            None => {
                let placement = mail_domain::archive::Placement::new(role, flags, Vec::new());
                let mut write = self.courier.store.write().await?;
                crate::runtime::assemble::keep(
                    &mut write,
                    self.courier.account.clone(),
                    vec![crate::runtime::assemble::Keep {
                        raw: bytes,
                        placement,
                    }],
                    now,
                )
                .await?;
                write.commit().await?;
            }
        }
        Ok(())
    }

    /// Record where a draft got to, without letting that record fail the drain.
    ///
    /// A missing draft is not an error worth propagating: the user may have deleted it while
    /// the outbox was backed off, and the message either was or was not accepted regardless.
    /// Failing here would leave the outbox entry settled and the pass reporting an error about
    /// something nobody is waiting on.
    async fn mark_draft(&self, draft: mail_domain::DraftId, state: SendState, now: Timestamp) {
        let written = async {
            let mut write = self.courier.store.write().await?;
            draft::set_state(&mut write, draft, &state, now).await?;
            write.commit().await?;
            Ok(())
        }
        .await;
        note_state(written);
    }

    /// Ask the server what it supports, and write down the answer.
    ///
    /// Capabilities are **discovered**, not configured — that is why `AccountCaps` is a separate
    /// type from `AccountPlan`, and why it carries `observed_at`. Until this existed the only
    /// writer was `account add`, storing the preset's *expectation*, and nothing ever replaced
    /// it: every account ran for ever on a guess. CONDSTORE could not be found, `MOVE` could not
    /// be found, and the `SPECIAL-USE` folder roles stayed empty, so three features that were
    /// fully implemented were unreachable at once.
    ///
    /// Two walks, because they answer different halves. The first result is written before the
    /// second runs: they are separate connections, and a `LIST` that fails afterwards should not
    /// discard what `CAPABILITY` already established.
    pub async fn refresh_caps(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<AccountCaps, RuntimeError> {
        let caps = self.server.supports(cancel).await?;
        let mut write = self.courier.store.write().await?;
        account::put_caps(&mut write, &self.courier.account, &caps).await?;
        write.commit().await?;
        self.believed = caps;
        let mut read = self.courier.store.read().await?;
        self.courier.caps = account::caps(&mut read, &self.courier.account).await?;
        drop(read);
        self.list_folders(cancel).await?;
        Ok(self.caps().clone())
    }

    async fn list_folders(&mut self, cancel: &CancellationToken) -> Result<(), RuntimeError> {
        self.courier
            .folders(&self.server, cancel, self.clock.now())
            .await?;
        self.believed = self.server.believed().await;
        Ok(())
    }

    /// How many folders the store holds for this account.
    async fn folders_held(&self) -> Result<usize, StoreError> {
        Ok(self.folders_listed().await?.len())
    }

    /// Ask the server for its folders, and write down the answer.
    ///
    /// The second half of [`AccountEngine::refresh_caps`] on its own, for when the list is
    /// wanted and the capabilities are not stale. The roles come with it, as they always have.
    pub async fn refresh_folders(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Vec<mail_domain::Folder>, RuntimeError> {
        self.list_folders(cancel).await?;
        Ok(self
            .folders_listed()
            .await?
            .into_iter()
            .map(|stored| stored.folder)
            .collect())
    }

    /// Whether this account has folders and none have been listed yet.
    ///
    /// Capabilities are re-read daily, and the folder list with them. An account added this
    /// morning would otherwise show no folders until tomorrow, and refuse to rename or delete
    /// any, so a sync pass asks as soon as it finds the list empty.
    pub async fn folders_unlisted(&self) -> bool {
        self.courier.plan.incoming.caps().folder_tree
            && self
                .folders_held()
                .await
                .map(|held| held == 0)
                // folders that cannot be counted are not taken for none: a pass reads them again
                .unwrap_or(false)
    }

    /// Queue the removal of a sent draft's copies from the server's Drafts folder
    /// ([`crate::runtime::server_drafts`]), where this account keeps them: an IMAP account whose server
    /// names a Drafts folder. Whether anything was queued.
    async fn drop_draft_copies(
        &self,
        draft: mail_domain::DraftId,
        now: Timestamp,
    ) -> Result<bool, RuntimeError> {
        // Where the server keeps drafts, if it does: not a Graph account's, nor Gmail's.
        let Some(path) =
            crate::runtime::server_drafts::drafts_folder(&self.courier.plan.incoming, self.caps())
        else {
            return Ok(false);
        };
        let mut read = self.courier.store.read().await?;
        let held = crate::read::draft(&mut read, draft).await?;
        drop(read);
        let Some(draft) = held else {
            // Deleted while it was on its way: nothing here names its copies any more.
            return Ok(false);
        };
        let mailbox = MailboxRef {
            account: self.courier.account.clone(),
            path,
        };
        let mut write = self.courier.store.write().await?;
        let queued =
            crate::runtime::server_drafts::queue_drop(&mut write, &draft, mailbox, now).await?;
        write.commit().await?;
        Ok(queued)
    }

    /// The server's path for a role, where it told us one.
    fn folder_for(&self, role: MailboxRole) -> Option<String> {
        self.believed
            .folders
            .0
            .iter()
            .find(|(_, known)| *known == role)
            .map(|(path, _)| path.clone())
    }

    /// Wait until the server has something new, or the caller interrupts.
    ///
    /// `IDLE` where the server offers it, which is the difference between mail appearing when it
    /// arrives and mail appearing up to five minutes later. Where it does not, this returns
    /// immediately and the caller falls back to its own interval — `WatchMode::Poll` is not a
    /// worse kind of watching, it is the absence of watching, and pretending otherwise by
    /// sleeping in here would hide the distinction from whoever has to schedule around it.
    ///
    /// Returns whether the server actually signalled. `false` means "no push available", so a
    /// caller can tell "nothing happened yet" from "do not wait on me".
    ///
    /// Cancellation is the whole reason `IoReady::Interrupt` exists: an `IDLE` with no traffic
    /// parks for as long as the server allows, so without a way in from outside, quitting the
    /// application would block on a socket that is behaving perfectly.
    pub async fn watch(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
    ) -> Result<bool, RuntimeError> {
        if !matches!(self.caps().watch, WatchMode::Idle) {
            return Ok(false);
        }
        self.courier.mailbox = mailbox.clone();
        // What this client has already synced, so mail that landed between the last pass and
        // this `IDLE` wakes the watch at once instead of waiting for the next, unrelated push.
        let uidnext = match self.courier.cursor().await {
            Ok(Some(SyncCursor::Imap { uidnext, .. })) => Some(uidnext),
            // a cursor that cannot be read is no cursor: the watch then waits for the next push
            _ => None,
        };
        let also: Vec<String> = match self.notify {
            Notify::Absent => Vec::new(),
            Notify::Unasked | Notify::Works => self.also.iter().map(|m| m.path.clone()).collect(),
        };
        let asking = !also.is_empty();
        match self
            .run(
                ProtoOp::Watch {
                    mailbox: mailbox.clone(),
                    uidnext,
                    also,
                },
                cancel,
            )
            .await
        {
            // The server took the other mailboxes, or was never asked to.
            Ok(ProtoOutcome::Woken) if asking => {
                self.notify = Notify::Works;
                Ok(true)
            }
            Ok(ProtoOutcome::Woken) => Ok(true),
            // No `NOTIFY`: nothing was sent past the capability check, and the other mailboxes
            // are the caller's to watch.
            Err(RuntimeError::Proto(ref e))
                if asking && mail_proto::lacks_capability(e, "NOTIFY") =>
            {
                self.notify = Notify::Absent;
                Ok(false)
            }
            // Any other completion is a server that answered something unexpected rather than
            // an error worth stopping for; the caller's interval still applies.
            Ok(_) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Whether what we believe about the server is old enough to be worth re-asking.
    ///
    /// A server gains and loses extensions across upgrades, and an account moved between
    /// providers keeps its row. Daily is often enough to notice, and rare enough to cost
    /// nothing; re-reading on every pass would be a wasted round trip every few minutes.
    pub fn caps_are_stale(&self, now: Timestamp) -> bool {
        now.duration_since(self.caps().observed_at) > jiff::SignedDuration::from_hours(24)
    }

    /// What is new in `mailbox`, as headers, at most `budget` ([`Courier::survey`]).
    pub async fn sync(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        self.courier.mailbox = mailbox.clone();
        let every = self.cadence.expunges;
        // Everything listed is held, so a message moved here without a word of where would have
        // been found.
        if self
            .courier
            .survey(&self.server, every, cancel, now, budget, &mut report)
            .await?
        {
            self.synced.push(mailbox.path.clone());
        }
        Ok(report)
    }

    /// Fetch bodies for messages held as headers alone, smallest first
    /// ([`Courier::bodies_in_parts`]): apart from [`AccountEngine::sync`], so an inbox can be used
    /// while they come.
    pub async fn fetch_bodies(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        self.courier.mailbox = mailbox.clone();
        self.courier
            .bodies_in_parts(&self.server, cancel, now, budget, &mut report)
            .await?;
        Ok(report)
    }

    /// Fetch one message's body now, whole, and store it: what the reader asks for when it opens
    /// a message a sync has not yet reached. A failure is returned and not folded into a report,
    /// for someone is waiting on this one.
    pub async fn fetch_body(
        &mut self,
        message: MessageId,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let remote = self
            .addresses_of(message)
            .await?
            .into_iter()
            .find(|remote| matches!(remote, RemoteRef::Imap { .. }))
            .ok_or_else(|| {
                RuntimeError::Proto(mail_proto::ProtoError::Unsupported(
                    "fetching a message that has no address this account can read".to_owned(),
                ))
            })?;
        self.courier.body(&self.server, remote, cancel, now).await
    }

    /// Fetch attachments left on the server, within `budget` ([`Courier::parts_left`]).
    pub async fn fetch_remote_parts(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        budget: PartBudget,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        self.courier.mailbox = mailbox.clone();
        self.courier
            .parts_left(&self.server, cancel, budget, &mut report)
            .await?;
        Ok(report)
    }

    /// Download one attachment left on the server, for the person opening or saving it
    /// ([`Courier::part`]).
    pub async fn fetch_part(
        &mut self,
        message: MessageId,
        section: &mail_domain::Section,
        cancel: &CancellationToken,
    ) -> Result<BlobHash, RuntimeError> {
        self.courier
            .part(&self.server, message, section, cancel)
            .await
    }

    /// Ask what changed and what went in `mailbox`, whichever is due ([`Courier::sweep`]).
    pub async fn sweep(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        self.courier.mailbox = mailbox.clone();
        let due = (self.cadence.flags, self.cadence.expunges);
        self.courier
            .sweep(&self.server, due, cancel, now, &mut report)
            .await?;
        Ok(report)
    }
}

// Written by hand rather than derived: the plan holds the account's configuration and a
// backend holds a credential factory, so a derived Debug would either not compile or print more
// than it should. This prints what is useful for a log and nothing that is secret.
impl<B: Backend> std::fmt::Debug for AccountEngine<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountEngine")
            .field("account", &self.courier.account)
            .field("address", &self.courier.plan.address)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_stopped_part_way_ends_with_what_it_had_and_says_so() {
        let mut report = SyncReport::default();
        assert!(!report.stopped_by(&RuntimeError::Store(StoreError::Busy)));
        assert!(report.needs_attention.is_empty());
        let partial = RuntimeError::from(crate::write::ChunkError {
            chunk: 1,
            written: crate::write::Ingested {
                patch: mail_domain::Patch {
                    id: mail_domain::ChangeId::generate(),
                    changes: Vec::new(),
                },
                keys_changed: false,
            },
            source: StoreError::Busy,
        });
        assert!(report.stopped_by(&partial));
        assert_eq!(report.needs_attention.len(), 1);
    }
}
