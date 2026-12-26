//! An IMAP account, kept in step with its server: what is new and what changed, its outbox, a
//! search, and the wait between passes.

mod wait;

use crate::runtime::courier::{Courier, PartBudget};
use crate::runtime::pass::Look;
use crate::runtime::pass::OUTBOX_LOOK;
use crate::runtime::sending::{self, Login};
use crate::runtime::server_drafts::Untried;
use crate::runtime::wanted::Wanted;
use crate::runtime::{RuntimeError, Searched, SyncReport};
use jiff::Timestamp;
use mail_auth::tokens::{Stored, TokenSource};
use mail_backends::Quota as _;
use mail_backends::socket::{Dial, Imap, Within};
use mail_domain::{
    AccountCaps, AccountId, AccountPlan, ArchiveMeans, BlobHash, Filter, Folder, LabelId,
    MailboxRef, MessageId, RemoteRef, SyncCursor, WatchMode,
};
use mail_net::time::Clock;
use mail_proto::Storage;
use mail_proto::backend::{Ask, ImapBackend, Told};
use mail_store::{Store, StoreError, account, folder, remote};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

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
pub struct ImapEngine {
    courier: Courier,
    /// The incoming server.
    server: Imap,
    /// What the server was last seen to support, before what the person chose is laid over it.
    believed: AccountCaps,
    secrets: mail_auth::Vault,
    cadence: Cadence,
    look: Look,
    /// The `/me` [`Outgoing::Graph`] sends through. Graph's own, except under test.
    graph_me: String,
    /// Keeps an OAuth account's tokens fresh between and within passes. `None` for a password
    /// account, and for an engine nobody gave one — which then signs in with what it was built
    /// with, as every engine did before a watch had to outlive an access token.
    tokens: Option<Arc<dyn TokenSource>>,
    /// The mailboxes besides the one watched that a watch also hears of through `NOTIFY`
    /// ([`ImapEngine::with_also`]).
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

impl ImapEngine {
    pub fn new(
        account: AccountId,
        plan: AccountPlan,
        backend: ImapBackend,
        store: Arc<Store>,
        secrets: mail_auth::Vault,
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
                synced: Vec::new(),
                plan,
                untried: Untried::Off,
            },
            believed,
            secrets,
            cadence: Cadence::default(),
            look: Look::Due,
            graph_me: mail_domain::providers::graph().me.as_str().to_owned(),
            tokens: None,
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
    /// Where it has not, the first watch finds out ([`ImapEngine::notifies`]) and these are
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

    /// How much a pass looks at: with [`Look::Everything`], nothing waits for its interval.
    pub(crate) fn looking(mut self, look: Look) -> Self {
        if look == Look::Everything {
            self.cadence.flags = Duration::ZERO;
            self.cadence.expunges = Duration::ZERO;
        }
        self.look = look;
        self
    }

    /// Override the default intervals.
    pub fn with_cadence(mut self, cadence: Cadence) -> Self {
        self.cadence = cadence;
        self
    }

    /// Open every connection to the incoming server with `dial` instead of a socket: a test's
    /// server in memory (`mail_net::testing::memory_transport`), which a paused clock can be
    /// run against where a loopback socket cannot.
    pub fn with_dial(mut self, dial: Dial) -> Self {
        self.server.set_dial(dial);
        self
    }

    /// Close the connection to the incoming server the last operation finished on, saying
    /// `LOGOUT` where the backend has words for it, and keep none: for the end of a pass, so a
    /// connection is not held open with nothing to do until the next pass finds it stale.
    pub async fn let_go(&mut self) {
        self.server.let_go().await;
    }

    /// Sync Gmail's drafts as other accounts' are. It is built against a fake and waits for a
    /// look at a real account ([`Untried`]).
    pub fn with_gmail_drafts_awaiting_a_real_account(mut self) -> Self {
        self.courier.untried = Untried::AwaitingARealAccount;
        self
    }

    /// Bring this account's drafts and the copies of them on its server into step
    /// ([`crate::runtime::drafts`]), where it keeps them.
    pub async fn sync_drafts(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.courier.sync_drafts(&self.server, cancel, now).await
    }

    /// Drain the outbox ([`Courier::drain`]), then remove the draft copies it, or a discard,
    /// left to go.
    pub async fn drain_outbox(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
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
        let mut report = SyncReport::default();
        self.courier
            .drain(
                &self.server,
                &self.server,
                &*outgoing,
                cancel,
                now,
                &mut report,
            )
            .await?;
        self.courier
            .remove_dropped_drafts(&self.server, cancel, now, &mut report)
            .await?;
        Ok(report)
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
        let caps = self.server.supports(self.clock.now(), cancel).await?;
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

    /// Whether the archive folder is known from the mail put in it and not yet from a listing.
    async fn archive_made(&self) -> Result<bool, StoreError> {
        let ArchiveMeans::MoveToFolder(path) = &self.caps().archive else {
            return Ok(false);
        };
        let mut read = self.courier.store.read().await?;
        let held = folder::get(&mut read, &self.courier.account, path).await?;
        Ok(held.is_some_and(|held| !held.listed))
    }

    /// Ask the server for its folders, and write down the answer.
    ///
    /// The second half of [`ImapEngine::refresh_caps`] on its own, for when the list is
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

    /// Whether the folders are to be listed again: none have been yet, a person asked for
    /// everything, or the archive folder was made since: archiving on a server without one makes it.
    ///
    /// Capabilities are re-read daily, and the folder list with them. An account added this
    /// morning would otherwise show no folders until tomorrow, and refuse to rename or delete
    /// any, so a sync pass asks as soon as it finds the list empty.
    pub async fn folders_unlisted(&self) -> bool {
        if !self.courier.plan.incoming.caps().folder_tree {
            return false;
        }
        if self.look == Look::Everything {
            return true;
        }
        // Folders that cannot be read are not taken for none: a pass reads them again.
        match self.folders_listed().await {
            Ok(listed) => listed.is_empty() || self.archive_made().await.unwrap_or(false),
            Err(_) => false,
        }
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
        let watch = Ask::Watch {
            mailbox: mailbox.clone(),
            uidnext,
            also,
        };
        let watched = self.server.run(watch, cancel).await;
        match watched.map_err(RuntimeError::from) {
            // The server took the other mailboxes, or was never asked to.
            Ok(Told::Woken) if asking => {
                self.notify = Notify::Works;
                Ok(true)
            }
            Ok(Told::Woken) => Ok(true),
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
    ///
    /// And at once where it is not known how the server archives, which every listing says:
    /// until then nothing filed here is sent.
    pub fn caps_are_stale(&self, now: Timestamp) -> bool {
        self.caps().archive == ArchiveMeans::LocalOnly
            || now.duration_since(self.caps().observed_at) > jiff::SignedDuration::from_hours(24)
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
            self.courier.synced.push(mailbox.path.clone());
        }
        Ok(report)
    }

    /// Fetch bodies for messages held as headers alone, smallest first
    /// ([`Courier::bodies_in_parts`]): apart from [`ImapEngine::sync`], so an inbox can be used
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

impl ImapEngine {
    /// Search the server for `filter`, and keep the headers of what it finds here.
    ///
    /// `labels` is every label this client knows on the account, by name, for `label:` on Gmail.
    /// [`Searched::Unsaid`], with nothing sent, when the query cannot be asked faithfully.
    pub async fn search(
        &mut self,
        filter: &Filter,
        labels: &[(LabelId, String)],
        now: Timestamp,
    ) -> Result<Searched, RuntimeError> {
        let folders: Vec<Folder> = self
            .folders_listed()
            .await?
            .into_iter()
            .map(|stored| stored.folder)
            .collect();
        let within = Within {
            server: &self.server,
            folders: &folders,
            caps: self.caps(),
        };
        self.courier
            .search(&self.server, &within, filter, labels, now)
            .await
    }

    /// The account's storage as the server counts it: `None` when the server offers no quota.
    pub async fn quota(&self) -> Result<Option<Storage>, RuntimeError> {
        Ok(self.server.quota().await?)
    }
}

// Written by hand rather than derived: the plan holds the account's configuration and a
// backend holds a credential factory, so a derived Debug would either not compile or print more
// than it should. This prints what is useful for a log and nothing that is secret.
impl std::fmt::Debug for ImapEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImapEngine")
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
