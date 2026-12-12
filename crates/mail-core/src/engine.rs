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

use account_core::Credential;
use tokio_util::sync::CancellationToken;

use crate::net::NetError;
use crate::net::Transport;
use crate::net::time::Clock;
use crate::runtime::error::Logged;
use crate::runtime::error::{UnusableCredential, refused_fresh};
use crate::runtime::pass::{
    OUTBOX_LOOK, dispatched, first_stored, given_up, hold_folder, note_state, reading, settle,
    writing,
};
use crate::runtime::sending::{self, Login, Outcome, SentCopy, Then};
use crate::runtime::{RuntimeError, SyncReport, drive, drive_within};
use crate::secrets::tokens::{AfterRefusal, Token, TokenSource};
use jiff::{SignedDuration, Timestamp};
use mail_domain::AccountId;
use mail_domain::mime::Posting;
use mail_domain::{
    AccountCaps, AccountPlan, BlobHash, Condstore, Endpoint, FetchSince, MailboxRef, MailboxRole,
    MessageId, Outgoing, PartTree, ProtoOp, RemoteRef, Resync, Retry, Retryable, SendState,
    SyncCursor, SystemFlag, Tls, UidValidity, WatchMode,
};
use mail_proto::backend::SmtpBackend;
use mail_proto::{Authentication, Backend, Moved, ProtoOutcome, SignIn, Submission};
use mail_logic::dispatch::Dispatch;
use mail_store::outbox::{Entry as OutboxEntry, Settle};
use mail_store::{Store, StoreError, account, draft, folder, message, outbox, remote, sync};
use std::sync::Arc;
use std::time::Duration;

mod decide;
mod partial;
mod quota;
pub mod schedule;
mod search;
mod split;
pub(crate) mod wait;

use decide::{
    Backlog, MailboxState, Survey, Wanted, all_held, bodies_wanted, due, header_batch,
    header_slice, headers_wanted, held_mark, may_have_found_nothing, resting_since, sized,
    survey_kind,
};

/// Bodies are fetched smallest band first.
///
/// Measured on a real maildrop: 90% of messages are 10% of the bytes and the hundred largest are
/// 80%, so the first band completes in about a minute and covers everything anyone actually
/// opens. Fetching in arrival order would spend that minute on one attachment.
const BANDS: [u64; 3] = [64 * 1024, 1024 * 1024, u64::MAX];

/// Put `wanted` in fetch order: smallest band first, and within a band the order it came in.
///
/// Stable on purpose. Callers pass messages newest first, and a sort that broke ties by size
/// would undo that inside every band — a 3 KB newsletter from 2019 ahead of this morning's 4 KB
/// reply, on a first sync the user is watching.
/// Above this, a large IMAP message is fetched as its text, and its attachments wait on the server
/// until someone opens one.
///
/// The second band's edge. Below it `BODY.PEEK[]` is a single round trip, and asking for
/// structure costs more than it saves. Above it, one attachment is most of
/// the bytes, and the structure is a few hundred.
const PARTED_ABOVE: u64 = BANDS[1];

/// How long a message that could not be read is left alone before it is asked for again, in
/// case it was the server's fault and not the message's.
const UNREADABLE_RETRY: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// Which leaves of a large message to download with it.
///
/// Every part that could be the body — text, not declared an attachment — whatever its size,
/// because the reader needs it and a stand-in could be taken for it. And anything small enough
/// for the first band, which is mostly inline images: fetching one later costs a round trip to
/// save a few kilobytes.
fn keep_now(node: &PartTree) -> bool {
    match node {
        PartTree::Leaf {
            mime,
            octets,
            attachment,
            ..
        } => (!attachment && mime.type_() == mime::TEXT) || *octets <= BANDS[0],
        PartTree::Multipart { .. } => true,
    }
}

/// How much of what a sync left on the server one pass fetches for an account kept offline.
///
/// Two bounds, because either alone lets a pass run long: a count, for a folder of many
/// middling attachments, and bytes, for a few enormous ones. The first part is always taken
/// whatever its size, or a part larger than the byte bound would never be fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartBudget {
    pub parts: u32,
    pub bytes: u64,
}

impl PartBudget {
    /// The prefix of `wanted`, in its order, that fits.
    pub fn take(self, wanted: Vec<message::RemotePart>) -> Vec<message::RemotePart> {
        let mut spent: u64 = 0;
        let mut out = Vec::new();
        for part in wanted.into_iter().take(self.parts as usize) {
            if !out.is_empty() && spent.saturating_add(part.size) > self.bytes {
                break;
            }
            spent = spent.saturating_add(part.size);
            out.push(part);
        }
        out
    }
}

/// Bodies fetched per operation from Microsoft Graph, which asks for each one separately.
const GRAPH_BODIES: usize = 10;

fn by_band(wanted: &mut [(RemoteRef, u64)]) {
    wanted.sort_by_key(|(_, size)| BANDS.iter().position(|&band| *size <= band));
}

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
    plan: AccountPlan,
    account: AccountId,
    backend: B,
    store: Arc<Store>,
    secrets: crate::secrets::Vault,
    cadence: Cadence,
    /// Where [`Outgoing::Graph`] posts. Graph's own address, except under test.
    graph_url: String,
    /// Keeps an OAuth account's tokens fresh between and within passes. `None` for a password
    /// account, and for an engine nobody gave one — which then signs in with what it was built
    /// with, as every engine did before a watch had to outlive an access token.
    tokens: Option<Arc<dyn TokenSource>>,
    /// Where an account that reads through Microsoft Graph sends its operations, in place of
    /// `backend` and a connection. `None` for every other account.
    graph: Option<crate::runtime::graph::read::Reader>,
    /// The mailboxes synced in full since the last drain: the folders a message the server moved
    /// without saying where has been looked for, counted when the drain begins
    /// ([`remote::unplaced::pass`](mail_store::remote::unplaced::pass)).
    synced: Vec<String>,
    /// Where connections to the incoming server come from in place of a socket: a test's server
    /// in memory ([`AccountEngine::with_dial`]). `None` in the program.
    dial: Option<Dial>,
    /// The connection to the incoming server the last operation finished on, or the one
    /// [`AccountEngine::reachable`] opened, for the next operation to go on.
    kept: Option<Kept>,
    /// The connection to the submission server the last submission was accepted on, signed in
    /// and open for the next, until the drain it is part of ends.
    sending: Option<(Kept, mail_proto::Open)>,
    /// The oldest a message may be dated and still have its body fetched by a body pass
    /// ([`AccountEngine::downloading_since`]). `None`, every message, unless the account was set
    /// to be downloaded only so far back.
    since: Option<Timestamp>,
    /// What the window is about to read and fetching itself, which a body pass fetches first and
    /// around ([`AccountEngine::with_wanted`]). Nothing, for an engine nobody gave any.
    wanted: crate::runtime::wanted::Wanted,
    /// What the server was last observed to support with what the person chose laid over it
    /// ([`mail_store::account::caps`]): folders picked for roles, and labels kept on the
    /// server or not. Read back from the store after each refresh. `None` while they chose
    /// nothing that changes it, and the backend's own belief stands.
    picked: Option<AccountCaps>,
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

/// How long a kept connection waits for the next operation before a new one is opened instead.
///
/// Long enough for what the store does between the steps of a pass, and far short of what a
/// server lets a quiet connection sit: thirty minutes for IMAP (RFC 9051 §5.4), five for SMTP
/// between commands (RFC 5321 §4.5.3.2.7). A NAT that forgets a quiet mapping sooner leaves a
/// socket that only [`NetError::Stalled`] would end, minutes later; a minute is not that.
const KEPT_FOR: SignedDuration = SignedDuration::from_secs(60);

/// How long a server has to answer the `QUIT` that ends a drain or the `LOGOUT` that ends a
/// pass.
const SAYING_GOODBYE: Duration = Duration::from_secs(5);

/// A connection kept from one operation for the next.
#[derive(Debug)]
struct Kept {
    transport: Transport,
    /// When the last operation on it finished, or it was opened.
    at: Timestamp,
    /// Whether a session has read its greeting and signed in: not yet, for the one
    /// [`AccountEngine::reachable`] opened, which the first operation takes as a new one.
    greeted: bool,
}

impl Kept {
    fn now(transport: Transport, greeted: bool, at: Timestamp) -> Self {
        Self {
            transport,
            at,
            greeted,
        }
    }

    /// Whether it has waited no longer than [`KEPT_FOR`].
    fn fresh(&self, now: Timestamp) -> bool {
        now.duration_since(self.at) < KEPT_FOR
    }
}

/// The RFC 3461 parameters a draft's request for delivery reports puts on the envelope: a report
/// when the message is delivered and when it fails, never one for a delay, which says only that a
/// server is still trying. Headers rather than the whole message come back, as a report needs
/// only enough to say which message it is about. `mail_proto::smtp` leaves them off, and still
/// submits, when the server does not offer `DSN`.
fn delivery_receipt(delivery: mail_domain::DeliveryReport) -> Option<mail_proto::smtp::Receipt> {
    match delivery {
        mail_domain::DeliveryReport::Unrequested => None,
        mail_domain::DeliveryReport::Requested => Some(mail_proto::smtp::Receipt {
            notify: mail_proto::smtp::Notify::On {
                success: true,
                failure: true,
                delay: false,
            },
            ret: mail_proto::smtp::Return::Headers,
            envid: None,
        }),
    }
}

/// Whether `e` is a submission connection that went away, or that the server closed with a 421
/// (RFC 5321 §3.8): what a kept one answers when the server has had enough of it.
fn let_go(e: &RuntimeError) -> bool {
    use mail_proto::ProtoError::{Throttled, UnexpectedEof};
    matches!(
        e,
        RuntimeError::Net(NetError::Io(_)) | RuntimeError::Proto(UnexpectedEof | Throttled { .. })
    )
}

/// Opens a connection to the incoming server in place of [`Transport::connect`]: what a test hands
/// [`AccountEngine::with_dial`] to play the server in memory, on a paused clock.
pub type Dial = Arc<
    dyn Fn() -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Transport, RuntimeError>> + Send>,
        > + Send
        + Sync,
>;

impl<B: Backend> AccountEngine<B> {
    pub fn new(
        account: AccountId,
        plan: AccountPlan,
        backend: B,
        store: Arc<Store>,
        secrets: crate::secrets::Vault,
    ) -> Self {
        Self {
            plan,
            account,
            backend,
            store,
            secrets,
            cadence: Cadence::default(),
            graph_url: crate::runtime::graph::send_mail(),
            tokens: None,
            graph: None,
            synced: Vec::new(),
            dial: None,
            kept: None,
            sending: None,
            since: None,
            wanted: crate::runtime::wanted::Wanted::default(),
            picked: None,
            also: Vec::new(),
            notify: Notify::Unasked,
            clock: Clock::system(),
        }
    }

    /// Read this account through Microsoft Graph: every operation goes to `reader`, over HTTPS,
    /// and none to the backend, which is then [`crate::runtime::graph::read::OverHttp`].
    /// Fetch bodies in the order `wanted` says, and leave out what it says the window is fetching
    /// itself. An engine without it fetches in the ordinary order.
    pub fn with_wanted(mut self, wanted: crate::runtime::wanted::Wanted) -> Self {
        self.wanted = wanted;
        self
    }

    pub fn with_graph_reader(mut self, reader: crate::runtime::graph::read::Reader) -> Self {
        self.graph = Some(reader);
        self
    }

    /// The store this engine keeps the account in.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Reads in a snapshot of its own.
    async fn read<T>(
        &self,
        read: impl AsyncFnOnce(&mut mail_store::Read) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        reading(&self.store, read).await
    }

    /// Writes in a transaction of its own, committed when `write` succeeds: never held across a
    /// wait on a server.
    async fn write<T>(
        &self,
        write: impl AsyncFnOnce(&mut mail_store::Write) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        writing(&self.store, write).await
    }

    /// Writes what a server said of a mailbox ([`crate::write::ingest`]), a chunk to a
    /// transaction. The mailbox's folder is held already.
    async fn ingest(
        &self,
        ingest: mail_domain::Ingest,
        now: Timestamp,
    ) -> Result<crate::write::Ingested, RuntimeError> {
        hold_folder(&self.store, &ingest.mailbox).await?;
        Ok(crate::write::ingest(&self.store, &self.account, ingest, &[], now).await?)
    }

    /// The bytes of the blob `hash`.
    async fn blob(&self, hash: BlobHash) -> Result<Vec<u8>, StoreError> {
        self.read(async |read| mail_store::blob::get(read, &hash).await)
            .await?
            .ok_or(StoreError::NotFound { what: "blob" })
    }

    /// What the server is believed to support: the Graph reader's, where there is one.
    pub fn caps(&self) -> &AccountCaps {
        if let Some(picked) = &self.picked {
            return picked;
        }
        match &self.graph {
            Some(reader) => reader.caps(),
            None => self.backend.caps(),
        }
    }

    /// Every address the last survey found, with a size where one is known.
    ///
    /// The backend's own memory of it: a sync takes it from [`Self::survey`] as a value, and
    /// only a body pass, which runs on its own later, reads it from here.
    fn surveyed(&self) -> Vec<(RemoteRef, u64)> {
        match &self.graph {
            Some(reader) => reader.surveyed(),
            None => self.backend.surveyed(),
        }
    }

    /// Whether the incoming server can be reached, checked once before a pass.
    ///
    /// A connection opened, for a server that has one, and kept for the pass's first operation
    /// rather than dropped: the question costs no connection the pass would not have opened.
    /// Opened afresh, even with one kept from before, so the answer is today's. Graph has no
    /// connection to open, and its first request answers the question soon enough.
    pub async fn reachable(&mut self) -> Result<(), RuntimeError> {
        if self.graph.is_some() {
            return Ok(());
        }
        self.kept = None;
        let transport = self.connect().await?;
        self.kept = Some(Kept::now(transport, false, self.clock.now()));
        Ok(())
    }

    /// Renew the account's access tokens as they near expiry, and once after a refusal.
    ///
    /// The backend's session factory must read its credential from the source's `Held` cell, or
    /// the renewed token never reaches a connection.
    pub fn with_tokens(mut self, tokens: Arc<dyn TokenSource>) -> Self {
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
    pub fn with_graph_url(mut self, url: impl Into<String>) -> Self {
        self.graph_url = url.into();
        self
    }

    /// Fetch bodies in a body pass only for messages dated at `since` or later: an account
    /// downloaded only so far back. What the window shows or opens is fetched whatever its age.
    pub fn downloading_since(mut self, since: Option<Timestamp>) -> Self {
        self.since = since;
        self
    }

    /// Tell the time and time every wait by `clock`: a test's paused one, in place of the wall's.
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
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
        self.dial = Some(dial);
        self
    }

    /// Where the incoming server lives. `None` for an account that keeps its mail here.
    fn incoming(&self) -> Option<(&str, u16, Tls)> {
        // No socket to open for Graph or JMAP: both are HTTPS. JMAP has an engine of its own
        // (`crate::runtime::jmap::JmapEngine`); an `AccountEngine` built for one connects nowhere.
        self.plan
            .incoming
            .server()
            .map(|server| (server.host.as_str(), server.port, server.tls))
    }

    /// Open a connection to the incoming server.
    ///
    /// Public so a caller can hold one of its own; the operations here go on the one they keep
    /// ([`Self::run_once`]).
    pub async fn connect(&self) -> Result<Transport, RuntimeError> {
        let (host, port, tls) = self
            .incoming()
            .ok_or(RuntimeError::NoServer("connect to"))?;
        match &self.dial {
            Some(dial) => dial().await,
            None => Ok(Transport::connect(host, port, tls).await?),
        }
    }

    /// Run one operation, with a token that is fresh — and, if the server refuses a token that
    /// looked valid, once more with a new one.
    ///
    /// Here rather than in each operation, because every one of them presents a token and a watch
    /// reaches all of them an hour in. A token can be refused before its expiry says it should
    /// be: revoked sessions, a clock that is wrong, an issuer that shortened a lifetime. One
    /// renewal answers that; a second would not, which is why [`TokenSource::after_refusal`] will not
    /// renew a token it minted for this reason already.
    async fn run(
        &mut self,
        op: ProtoOp,
        cancel: &CancellationToken,
    ) -> Result<ProtoOutcome, RuntimeError> {
        self.run_leaving(op, cancel, None).await
    }

    /// [`Self::run_leaving`], once per IMAP mailbox the operation's messages are in
    /// ([`split::per_mailbox`]).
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
        let mut parts = split::per_mailbox(op);
        if parts.len() == 1 {
            let op = parts.pop().expect("one part");
            return self.run_leaving(op, cancel, leaving).await;
        }
        let mut parts = parts.into_iter();
        while let Some(part) = parts.next() {
            let into = mail_proto::backend::imap::move_target(self.caps(), &part);
            match self.run_leaving(part.clone(), cancel, leaving).await {
                Ok(outcome) => {
                    // Answered, whatever recording where it went says next.
                    progress.answered.push(part);
                    match outcome {
                        ProtoOutcome::Moved(moved) => self.moved(&moved, into.as_deref())?,
                        ProtoOutcome::Copied(copied) => self.copied(&copied)?,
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

    /// [`Self::run`], with the moment a submission leaves: its `Date` is set to `leaving` on
    /// the way out. `None` for everything that is not a submission.
    async fn run_leaving(
        &mut self,
        op: ProtoOp,
        cancel: &CancellationToken,
        leaving: Option<Timestamp>,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let Some(tokens) = &self.tokens else {
            return self.run_once(op, cancel, leaving).await;
        };
        let token = match op {
            ProtoOp::Submit { .. } => Token::Sending,
            _ => Token::Incoming,
        };
        let before = match token {
            Token::Incoming => Some(tokens.current(token).await?),
            Token::Sending => None,
        };
        tokens.ahead(token).await?;
        // A connection kept from before a renewal is signed in with the token it replaced, so
        // the operation goes on a new one, which presents the renewed token. Only the incoming
        // one: the submission connection lasts a drain, and reading the sending token is a
        // read of the secret store.
        if let Some(before) = before
            && tokens.current(token).await? != before
        {
            self.kept = None;
        }
        let first = self.run_once(op.clone(), cancel, leaving).await;
        let refused = matches!(&first, Err(e) if matches!(e.retry(), Retry::NeedsReauth));
        let Some(tokens) = self.tokens.as_ref().filter(|_| refused) else {
            return first;
        };
        match tokens.after_refusal(token).await? {
            AfterRefusal::TryAgain => self
                .run_once(op, cancel, leaving)
                .await
                .map_err(refused_fresh),
            AfterRefusal::StillRefused => first.map_err(refused_fresh),
            AfterRefusal::NotRenewable => first,
        }
    }

    /// Run one operation to completion, on the connection the last one finished on where it can.
    ///
    /// A pass is many operations — capabilities, a survey and a header band per mailbox, bodies,
    /// sections, the outbox — and a connection each was a TLS handshake and a sign-in each. A
    /// session reads the server's greeting before issuing anything, so a second one on the same
    /// socket would wait for ever for a greeting already spent, which is how this once hung; so
    /// the backend is told when it is resuming ([`Backend::resume`]), and its session begins
    /// with its first command. A backend that cannot resume has a new connection every time.
    ///
    /// A kept connection that fails fails its operation, as a new one would have, and the next
    /// operation opens another: kept no longer than [`KEPT_FOR`], it has not outlived the
    /// server's patience, so what ended it is what would have ended a new one.
    async fn run_once(
        &mut self,
        op: ProtoOp,
        cancel: &CancellationToken,
        leaving: Option<Timestamp>,
    ) -> Result<ProtoOutcome, RuntimeError> {
        // Submission is a different server on a different port speaking a different protocol.
        // Sending it to the incoming backend is how `ProtoOp::Submit` got refused by POP3 as
        // "unsupported" — a true statement about the wrong backend.
        if matches!(op, ProtoOp::Submit { .. }) {
            return self.submit(op, cancel, leaving).await;
        }
        if self.graph.is_some() {
            return self.run_graph(op, cancel).await;
        }
        // An upload's bytes are a blob, and reading one is this crate's to do. Staged here, per
        // attempt, rather than by the caller: a retry after a renewed sign-in runs this again,
        // and bytes staged once would already have been spent by the first attempt.
        if let ProtoOp::Append { raw, .. } = &op {
            let bytes = self.blob(*raw).await?;
            self.backend.stage_append(bytes);
        }
        // A draft's copy is made from the draft as it stands now, so what waited sends the
        // latest; one with nothing to put there any more is done with.
        if let ProtoOp::KeepDraft { draft, .. } = &op {
            // L5: `server_drafts::copy` is asked as `async fn copy(&Store, DraftId)`.
            match crate::runtime::server_drafts::copy(&self.store, *draft).await? {
                Some(bytes) => self.backend.stage_append(bytes),
                None => return Ok(ProtoOutcome::Applied),
            }
        }
        // A watch is quiet by design, parked in IDLE until there is news, and `wait` ends it at
        // `IDLE_REARM`; this is only the floor under that. Anything else that goes this quiet
        // is a connection that is gone.
        let quiet = match op {
            ProtoOp::Watch { .. } => crate::runtime::IDLE_REARM + crate::runtime::drive::QUIET,
            _ => crate::runtime::drive::QUIET,
        };
        // Asked last, so nothing that can fail comes between the backend agreeing to resume and
        // the operation beginning.
        let now = self.clock.now();
        let kept = self
            .kept
            .take()
            .filter(|kept| kept.fresh(now) && (!kept.greeted || self.backend.resume(&op)));
        let mut transport = match kept {
            Some(kept) => kept.transport,
            None => self.connect().await?,
        };
        let mut step = BackendMachine {
            backend: &mut self.backend,
            op: Some(op),
        };
        let outcome = drive_within(&mut step, &mut transport, cancel, quiet).await?;
        // Interrupted, a session may have stopped with a command still unanswered, and the
        // answer would arrive in the middle of the next.
        if !cancel.is_cancelled() {
            self.kept = Some(Kept::now(transport, true, self.clock.now()));
        }
        Ok(outcome)
    }

    /// Run one operation through Microsoft Graph, and remap whatever it moved.
    ///
    /// The token is Graph's, kept as the account's outgoing credential: an account that reads
    /// through Graph presents the same one it sends with. Remapped here, per attempt, so a move
    /// made before a later failure in the same batch is not forgotten.
    async fn run_graph(
        &mut self,
        op: ProtoOp,
        cancel: &CancellationToken,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let access = match self.presented(Token::Sending).await {
            Ok(Credential::OAuth { access, .. }) => access,
            _ => {
                return Err(UnusableCredential::NoGraphSignIn {
                    address: self.plan.address.clone(),
                }
                .into());
            }
        };
        let staged = match &op {
            ProtoOp::Append { raw, .. } => Some(self.blob(*raw).await?),
            _ => None,
        };
        let Some(reader) = self.graph.as_mut() else {
            return Err(RuntimeError::Net(NetError::Unsupported(
                "this account does not read through Microsoft Graph".to_owned(),
            )));
        };
        let outcome = tokio::select! {
            outcome = reader.run(op, access.expose(), staged) => outcome,
            () = cancel.cancelled() => Err(RuntimeError::Cancelled),
        };
        let (moves, copies) = (reader.take_moves(), reader.take_copies());
        let account = self.account.clone();
        self.write(async |write| {
            for (from, to) in &moves {
                remote::remap(write, &account, from, to).await?;
            }
            for (from, to) in &copies {
                remote::copied(write, &account, from, to).await?;
            }
            Ok(())
        })
        .await?;
        outcome
    }

    /// A backend that can submit exactly one message for this account.
    ///
    /// Built per submission rather than held, because it closes over the credential and a
    /// long-lived copy of a password is a copy waiting to be logged. The closure is the only
    /// thing that holds it; `SmtpBackend` itself never sees it.
    async fn submitter(&self) -> Result<SmtpBackend, RuntimeError> {
        let server = self.plan.outgoing.server().ok_or_else(|| {
            RuntimeError::Net(NetError::Unsupported(
                "this account does not submit over SMTP".to_owned(),
            ))
        })?;
        let (port, tls) = (server.port, server.tls);
        let (host, ehlo) = (server.host.clone(), self.plan.ehlo_or("mailo.invalid"));
        let (username, sasl) = (self.plan.username(), self.plan.sasl());
        // Most providers authenticate submission with the same secret as retrieval, which is
        // what `AuthPlan` means by covering both directions. A separate outgoing secret is
        // preferred where one was stored, because a few hosts really do differ.
        let credential = match &self.tokens {
            Some(tokens) => tokens.current(Token::Sending).await?,
            None => match self.secret(crate::secrets::Slot::OutgoingPassword).await {
                Ok(credential) => credential,
                Err(_) => self.secret(crate::secrets::Slot::IncomingPassword).await?,
            },
        };
        let auth = Authentication::SignIn(SignIn {
            username,
            credential: mail_accounts::credential_from_service(&credential)
                .map_err(mail_proto::ProtoError::from)?,
            sasl,
        });
        // The incoming backend's capabilities. They describe the *account*, not the socket:
        // `SmtpBackend` reads none of the IMAP-shaped fields, and giving it a second, emptier
        // set would mean two answers to one question.
        let caps = self.caps().clone();
        Ok(SmtpBackend::new(
            self.account.clone(),
            caps,
            Box::new(move |envelope: mail_proto::Envelope| {
                Ok(Submission {
                    ehlo: ehlo.clone(),
                    host: host.clone(),
                    port,
                    tls,
                    auth: auth.clone(),
                    // Straight from the Envelope. Re-deriving either of these from `message`
                    // would lose the `Bcc` recipients, which its headers deliberately omit.
                    mail_from: envelope.mail_from,
                    recipients: envelope.recipients,
                    receipt: envelope.receipt,
                    message: envelope.message,
                })
            }),
        ))
    }

    /// The credential to present for `token`: the token source's when the account has one, which
    /// is the only place an OAuth token comes from, else what the account's secrets hold.
    async fn presented(&self, token: Token) -> Result<Credential, RuntimeError> {
        match &self.tokens {
            Some(tokens) => Ok(tokens.current(token).await?),
            None => {
                self.secret(match token {
                    Token::Sending => crate::secrets::Slot::OutgoingPassword,
                    Token::Incoming => crate::secrets::Slot::IncomingPassword,
                })
                .await
            }
        }
    }

    async fn secret(&self, purpose: crate::secrets::Slot) -> Result<Credential, RuntimeError> {
        Ok(self
            .secrets
            .get(&crate::secrets::Entry::new(&self.account, purpose))
            .await?)
    }

    /// Submit one composed message, over a connection to the outgoing server: the one the last
    /// submission of this drain was accepted on, where there is one.
    ///
    /// `leaving` replaces the frozen `Date`, so a message held in the outbox — scheduled, or
    /// waiting out a lid that was shut — says when it left rather than when Send was pressed.
    /// Only that one field changes (`email_headers::date::replace`), and it is safe to change because this
    /// client signs nothing: there is no DKIM signature over the header for it to break.
    async fn submit(
        &mut self,
        op: ProtoOp,
        cancel: &CancellationToken,
        leaving: Option<Timestamp>,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let ProtoOp::Submit {
            raw,
            ref mail_from,
            ref rcpt_to,
            delivery,
            ..
        } = op
        else {
            return Err(RuntimeError::Net(NetError::Unsupported(
                "submit() called with something other than a submission".to_owned(),
            )));
        };
        // Every way of sending is named here, so a way added to `Outgoing` that is not is an
        // error to compile, not a message posted to the wrong company.
        let outgoing = match &self.plan.outgoing {
            Outgoing::Nowhere => return Err(RuntimeError::NoServer("send from")),
            // Submitted by `crate::runtime::jmap::JmapEngine`, which holds the session this needs.
            Outgoing::Jmap => {
                return Err(RuntimeError::Net(NetError::Unsupported(
                    "a JMAP account sends through its JMAP engine".to_owned(),
                )));
            }
            Outgoing::Graph => {
                let message = self.leaving_bytes(raw, leaving).await?;
                return self.submit_to_graph(&message, rcpt_to).await;
            }
            Outgoing::Smtp(Endpoint { host, port, tls }) => (host.to_owned(), *port, *tls),
        };
        let message = self.leaving_bytes(raw, leaving).await?;
        let resent = email_headers::date::is_resent(&message);
        let posting = Posting {
            mail_from: mail_from.clone(),
            rcpt_to: rcpt_to.clone(),
            message,
            delivery,
        };
        let now = self.clock.now();
        let kept = self.sending.take().filter(|(kept, _)| kept.fresh(now));
        // Once more on a new connection, where the kept one was let go: by the server, or with
        // a 421 that closes it. Every message before this one was accepted at its dot and is
        // settled, so only this one goes again, and it had not been.
        let again = kept.as_ref().map(|_| (posting.clone(), op.clone()));
        let sent = match (
            self.submit_on(&outgoing, posting, op, kept, cancel).await,
            again,
        ) {
            (Err(e), Some((posting, op))) if let_go(&e) => {
                self.submit_on(&outgoing, posting, op, None, cancel).await
            }
            (done, _) => done,
        };
        sent.map_err(|e| crate::runtime::sending::redirect_refused(e, resent))
    }

    /// Submit `posting` on `kept`, or on a new connection to `outgoing`, and keep the
    /// connection open for the next submission once the server has accepted this one.
    async fn submit_on(
        &mut self,
        (host, port, tls): &(String, u16, Tls),
        posting: Posting,
        op: ProtoOp,
        kept: Option<(Kept, mail_proto::Open)>,
        cancel: &CancellationToken,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let mut backend = self.submitter().await?;
        let (transport, on) = match kept {
            Some((kept, on)) => (Some(kept.transport), Some(on)),
            None => (None, None),
        };
        backend.stage_open(
            mail_proto::Envelope {
                mail_from: posting.mail_from,
                recipients: posting.rcpt_to,
                receipt: delivery_receipt(posting.delivery),
                message: posting.message,
            },
            on,
        )?;
        let mut transport = match transport {
            Some(transport) => transport,
            None => Transport::connect(host, *port, *tls).await?,
        };
        let mut step = BackendMachine {
            backend: &mut backend,
            op: Some(op),
        };
        let outcome = drive(&mut step, &mut transport, cancel).await;
        // Before the outcome is looked at, so a message the server refused for its size still
        // leaves the size it takes written down for the next one composed.
        self.heard_size(backend.size_limit()).await;
        let outcome = outcome?;
        if let Some(on) = backend.left_open().filter(|_| !cancel.is_cancelled()) {
            self.sending = Some((Kept::now(transport, true, self.clock.now()), on));
        }
        Ok(outcome)
    }

    /// Write down the largest message the submission server said it takes, for the composer to
    /// measure the next message against. `SIZE` with no number, or zero, states no limit (RFC
    /// 1870 §4); a server that said nothing of it, or was never heard, leaves what was known.
    async fn heard_size(&self, size: &mail_proto::SizeLimit) {
        let octets = match size {
            mail_proto::SizeLimit::Absent => return,
            mail_proto::SizeLimit::Limited(octets) if *octets > 0 => Some(*octets),
            mail_proto::SizeLimit::Limited(_) | mail_proto::SizeLimit::Unlimited => None,
        };
        // Only a measure for the composer: a store that cannot keep it costs the send nothing.
        self.write(async |write| account::put_send_limit(write, &self.account, octets).await)
            .await
            .or_log("the submission server's size limit could not be kept");
    }

    /// Say `QUIT` on the submission connection a drain kept, and close it.
    ///
    /// Whatever the server answers, or nothing: every message that went on it was accepted at
    /// its dot, and nothing said now can change that.
    async fn quit_sending(&mut self) {
        let Some((mut kept, _)) = self.sending.take() else {
            return;
        };
        let goodbye = async {
            kept.transport
                .satisfy(&mail_proto::IoNeed::Write(b"QUIT\r\n".to_vec()))
                .await?;
            kept.transport.satisfy(&mail_proto::IoNeed::Read).await
        };
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the answer is not needed: the connection closes when `kept` goes, said or not"
        )]
        let _ = crate::net::within(SAYING_GOODBYE, "saying goodbye", goodbye).await;
    }

    /// Close the connection to the incoming server the last operation finished on, saying
    /// `LOGOUT` where the backend has words for it, and keep none: for the end of a pass, so a
    /// connection is not held open with nothing to do until the next pass finds it stale.
    pub async fn let_go(&mut self) {
        let farewell = self.backend.farewell();
        let Some(mut kept) = self.kept.take() else {
            return;
        };
        let Some(bytes) = farewell.filter(|_| kept.greeted) else {
            return;
        };
        let goodbye = async {
            kept.transport
                .satisfy(&mail_proto::IoNeed::Write(bytes))
                .await?;
            kept.transport.satisfy(&mail_proto::IoNeed::Read).await
        };
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the answer is not needed: the connection closes when `kept` goes, said or not"
        )]
        let _ = crate::net::within(SAYING_GOODBYE, "saying goodbye", goodbye).await;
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
        sending::sent_copy(&self.plan, self.folder_for(MailboxRole::Sent))
    }

    /// Keep what was just submitted as `raw`, dated `at`, as [`Self::sent_copy`] says: kept
    /// here in Sent (see [`crate::runtime::assemble::sent`]), or queued as an upload into the server's
    /// Sent mailbox so that going offline or a refusal retries it like any other operation.
    ///
    /// The copy is the message that went, with the blind recipients named in a `Bcc` field
    /// (RFC 5322 §3.6.3): the transmitted bytes never had one, and the sender's copy should.
    /// The stored message when kept here; `None` for an upload, which a sync finds in Sent.
    async fn keep_sent(
        &self,
        how: &SentCopy,
        raw: BlobHash,
        rcpt_to: &[String],
        at: Timestamp,
    ) -> Result<Option<MessageId>, RuntimeError> {
        let sent = self.leaving_bytes(raw, Some(at)).await?;
        let copy = mail_domain::mime::with_blind(&sent, rcpt_to);
        match how {
            SentCopy::Server => Ok(None),
            SentCopy::Here => {
                crate::runtime::assemble::sent(&self.store, self.account.clone(), copy, at).await
            }
            SentCopy::Upload(path) => {
                self.write(async |write| {
                    let raw = mail_store::blob::put(write, &copy).await?;
                    crate::write::enqueue(
                        write,
                        &self.account,
                        mail_domain::RemoteIntent::Append {
                            mailbox: MailboxRef {
                                account: self.account.clone(),
                                path: path.clone(),
                            },
                            flags: vec![SystemFlag::Seen],
                            date: Some(at),
                            raw,
                        },
                        // Nothing to undo: an upload changes nothing here until it has happened.
                        &mail_domain::Patch {
                            id: mail_domain::ChangeId::generate(),
                            changes: Vec::new(),
                        },
                        None,
                        at,
                    )
                    .await
                })
                .await?;
                Ok(None)
            }
        }
    }

    /// Submit through Microsoft Graph, for an account whose plan says [`Outgoing::Graph`].
    ///
    /// The token is the account's *outgoing* credential: a Graph access token, which the caller
    /// minted from the sign-in's refresh token before the pass (`tokens::graph_token`). The
    /// incoming one is for Exchange's IMAP and Graph refuses it. Graph files the sent copy
    /// itself, and does not say where.
    async fn submit_to_graph(
        &self,
        message: &[u8],
        rcpt_to: &[String],
    ) -> Result<ProtoOutcome, RuntimeError> {
        let credential = self.presented(Token::Sending).await?;
        let account_core::Credential::OAuth { access, .. } = credential else {
            return Err(UnusableCredential::GraphNeedsToken.into());
        };
        let http = crate::net::http::http_client()?;
        crate::runtime::graph::send_mime(&http, &self.graph_url, access.expose(), message, rcpt_to)
            .await?;
        Ok(ProtoOutcome::Submitted { remote: None })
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
        self.quit_sending().await;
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
            self.write(async |write| {
                remote::unplaced::pass(write, &self.account, &synced).await
            })
            .await?;
        }
        let due = self
            .read(async |read| outbox::due(read, &self.account, now).await)
            .await?;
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
                self.read(async |read| partial::held(read, &entry.messages).await)
                    .await?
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
                        settle(&self.store, &self.account, id, row.clone(), now).await?;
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
                            Some((raw, rcpt_to)) => match self
                                .keep_sent(&copy, raw, &rcpt_to, now)
                                .await
                            {
                                Ok(kept) => kept,
                                // Sent whatever this says: failing the drain over the copy
                                // would report as unsent a message the server accepted.
                                Err(e) => {
                                    report
                                        .needs_attention
                                        .push(format!("sent, but no copy kept in Sent: {e}"));
                                    None
                                }
                            },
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
        report.still_queued = self
            .read(async |read| {
                outbox::due(
                    read,
                    &self.account,
                    now + jiff::SignedDuration::from_hours(24 * 365),
                )
                .await
            })
            .await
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
        let dispatched = self
            .read(async |read| dispatched(read, entry.id).await)
            .await?;
        match dispatched {
            Dispatch::Send(op) => Ok(Some(OutboxEntry { op, ..entry })),
            Dispatch::Wait => Ok(None),
            Dispatch::Moot => {
                settle(&self.store, &self.account, entry.id, Settle::Ok, now).await?;
                Ok(None)
            }
            Dispatch::Lost(reason) => {
                // A move leaves alone what is already where it was taking it.
                let target = mail_proto::backend::imap::move_target(self.caps(), &entry.op);
                let done = match &target {
                    Some(folder) => {
                        self.read(async |read| {
                            partial::already_there(read, &entry.messages, folder).await
                        })
                        .await?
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
                            &self.store,
                            &self.account,
                            entry.id,
                            Settle::InPart { done },
                            now,
                        )
                        .await?;
                    }
                    None => {
                        given_up(&self.store, &self.account, entry.id, reason, now, report).await?;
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
        self.write(async |write| {
            for one in moved {
                match &one.to {
                    Some(to) => {
                        remote::remap(write, &self.account, &one.from, to).await?;
                    }
                    None => remote::unmap(write, &self.account, &one.from, into).await?,
                }
            }
            Ok(())
        })
        .await?;
        Ok(())
    }

    /// Keep the address each copy was given, beside the message it is a copy of. A copy whose
    /// address the server did not say is found by the next sync of its folder, by identity.
    async fn copied(&self, copied: &[Moved]) -> Result<(), RuntimeError> {
        self.write(async |write| {
            for one in copied {
                if let Some(to) = &one.to {
                    remote::copied(write, &self.account, &one.from, to).await?;
                }
            }
            Ok(())
        })
        .await?;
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
        let role = self.role_of(&mailbox);
        match remote {
            Some(remote) => {
                crate::runtime::assemble::appended(
                    &self.store,
                    self.account.clone(),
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
                let mut write = self.store.write().await?;
                crate::runtime::assemble::keep(
                    &mut write,
                    self.account.clone(),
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
        note_state(
            self.write(async |write| draft::set_state(write, draft, &state, now).await)
                .await,
        );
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
        now: Timestamp,
    ) -> Result<AccountCaps, RuntimeError> {
        if let ProtoOutcome::Caps(caps) = self.run(ProtoOp::FetchCaps, cancel).await? {
            self.write(async |write| account::put_caps(write, &self.account, &caps).await)
                .await?;
        }
        // Folder roles, where the protocol has folders at all. A backend without them answers
        // something other than `Caps`, and this falls back to what the backend already believes
        // rather than treating it as a failure.
        let outcome = self.run(ProtoOp::ListFolders, cancel).await?;
        let caps = match outcome {
            ProtoOutcome::Folders { caps, listed } => {
                self.listed_inbox(&listed)?;
                self.keep_listing(listed, &caps.folders).await?;
                *caps
            }
            ProtoOutcome::Caps(caps) => *caps,
            _ => self.caps().clone(),
        };
        let caps = match self.graph.as_ref() {
            Some(_) => {
                let held = self.folders_held().await?;
                self.graph.as_mut().map_or(caps, |reader| reader.observed(now, held))
            }
            None => caps,
        };
        self.write(async |write| account::put_caps(write, &self.account, &caps).await)
            .await?;
        self.repick().await?;
        Ok(self.caps().clone())
    }

    /// Read back what was just written, with the person's picked folders over it, for the
    /// rest of this engine's life to file by.
    async fn repick(&mut self) -> Result<(), RuntimeError> {
        let (picked, keep_labels) = self
            .read(async |read| {
                let picked = folder::list(read, &self.account)
                    .await?
                    .iter()
                    .any(|stored| stored.picked);
                let keep_labels = account::get(read, &self.account)
                    .await?
                    .is_none_or(|stored| stored.keep_labels);
                Ok((picked, keep_labels))
            })
            .await?;
        // Nothing the person said changes what the backend believes only when they picked no
        // folder and chose to keep their labels on the server.
        self.picked = match !picked && keep_labels {
            true => None,
            false => {
                self.read(async |read| account::caps(read, &self.account).await)
                    .await?
            }
        };
        Ok(())
    }

    /// How many folders the store holds for this account.
    async fn folders_held(&self) -> Result<usize, StoreError> {
        Ok(self
            .read(async |read| folder::list(read, &self.account).await)
            .await?
            .len())
    }

    /// Keeps `listed` as the account's folders, the folder work still queued laid over it, each
    /// with the role `roles` gives it. A mailbox's folder is held before anything is written
    /// into it.
    async fn keep_listing(
        &self,
        listed: Vec<mail_domain::Folder>,
        roles: &mail_domain::FolderRoles,
    ) -> Result<(), StoreError> {
        self.write(async |write| {
            let work = outbox::folder_work(write, &self.account).await?;
            let listing: Vec<folder::Listed> =
                mail_domain::folder::layered(self.account.clone(), listed, &work)
                    .into_iter()
                    .map(|folder| folder::Listed {
                        role: roles.role(&folder.path),
                        folder,
                    })
                    .collect();
            folder::replace_listing(write, &self.account, &listing).await
        })
        .await
    }

    /// Ask the server for its folders, and write down the answer.
    ///
    /// The second half of [`AccountEngine::refresh_caps`] on its own, for when the list is
    /// wanted and the capabilities are not stale. The roles come with it, as they always have.
    pub async fn refresh_folders(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<Vec<mail_domain::Folder>, RuntimeError> {
        // A protocol without folders answers something else, and that is not a failure.
        if let ProtoOutcome::Folders { caps, listed } =
            self.run(ProtoOp::ListFolders, cancel).await?
        {
            self.listed_inbox(&listed)?;
            self.keep_listing(listed, &caps.folders).await?;
            let caps = match self.graph.as_ref() {
                Some(_) => {
                    let held = self.folders_held().await?;
                    self.graph
                        .as_mut()
                        .map_or(*caps, |reader| reader.observed(now, held))
                }
                None => *caps,
            };
            self.write(async |write| account::put_caps(write, &self.account, &caps).await)
                .await?;
            self.repick().await?;
        }
        Ok(self
            .read(async |read| folder::list(read, &self.account).await)
            .await?
            .into_iter()
            .map(|stored| stored.folder)
            .collect())
    }

    /// Refuse an IMAP or Graph listing with no inbox in it.
    ///
    /// Every IMAP account has one (RFC 3501 §5.1), and every Exchange mailbox answers to Graph's
    /// well-known `inbox`, so a list without it is a list that went wrong, and kept it would be
    /// an account with no folders that nothing complained about. Said once, plainly, and
    /// nothing stored: the folders and roles already held stay.
    fn listed_inbox(&self, listed: &[mail_domain::Folder]) -> Result<(), RuntimeError> {
        let has_one = self.plan.incoming.caps().folder_tree;
        let inbox = listed
            .iter()
            .any(|f| f.special == Some(mail_domain::SpecialUse::Inbox));
        if has_one && !inbox {
            return Err(RuntimeError::NoInbox);
        }
        Ok(())
    }

    /// Whether this account has folders and none have been listed yet.
    ///
    /// Capabilities are re-read daily, and the folder list with them. An account added this
    /// morning would otherwise show no folders until tomorrow, and refuse to rename or delete
    /// any, so a sync pass asks as soon as it finds the list empty.
    pub async fn folders_unlisted(&self) -> bool {
        self.plan.incoming.caps().folder_tree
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
            crate::runtime::server_drafts::drafts_folder(&self.plan.incoming, self.caps())
        else {
            return Ok(false);
        };
        let Some(draft) = self
            .read(async |read| draft::get(read, draft).await)
            .await?
        else {
            // Deleted while it was on its way: nothing here names its copies any more.
            return Ok(false);
        };
        let mailbox = MailboxRef {
            account: self.account.clone(),
            path,
        };
        // L5: `server_drafts::queue_drop` is asked as `async fn(&Store, &draft::Record, MailboxRef, Timestamp)`.
        crate::runtime::server_drafts::queue_drop(&self.store, &draft, mailbox, now).await
    }

    /// The server's path for a role, where it told us one.
    fn folder_for(&self, role: MailboxRole) -> Option<String> {
        self.backend
            .caps()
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
        // What this client has already synced, so mail that landed between the last pass and
        // this `IDLE` wakes the watch at once instead of waiting for the next, unrelated push.
        let uidnext = match self.read(async |read| sync::cursor(read, mailbox).await).await {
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
    ///
    /// A Graph account whose stored interval is slower than its folders now allow is stale at
    /// once ([`Reader::polls_behind`](crate::runtime::graph::read::Reader::polls_behind)): it was written
    /// when Graph was polled every minute, and would otherwise keep that for up to a day. The
    /// folders are counted as the store holds them, as [`AccountEngine::refresh_caps`] counts
    /// them, so a refresh settles it and the next pass does not ask again.
    pub async fn caps_are_stale(&self, now: Timestamp) -> bool {
        let dated =
            now.duration_since(self.caps().observed_at) > jiff::SignedDuration::from_hours(24);
        if dated {
            return true;
        }
        let Some(reader) = self.graph.as_ref() else {
            return false;
        };
        self.folders_held()
            .await
            .or_log("the folders could not be counted")
            .is_some_and(|held| reader.polls_behind(held))
    }

    /// A first or incremental sync: survey, then headers, then bodies smallest band first.
    ///
    /// Headers before bodies is not only about speed. On POP3 `RETR` sets the seen flag and
    /// `TOP` does not, so fetching whole messages to populate a list view would mark the user's
    /// entire mailbox read in their webmail.
    pub async fn sync(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
    ) -> Result<SyncReport, RuntimeError> {
        if self.graph.is_some() {
            return self.sync_graph(mailbox, cancel, now, budget).await;
        }
        let mut report = SyncReport::default();

        // Ask only for what arrived since everything listed was last held, unless a whole
        // listing is due. A whole one on every pass was the mailbox's every UID and flag, every
        // few minutes, for every followed mailbox, however large and however quiet.
        let state = self.mailbox_state(mailbox).await?;
        let mut survey = survey_kind(&state, self.cadence.expunges, now);
        let mut surveyed = self.survey(mailbox, &survey, cancel).await?;
        if survey.redo(
            surveyed
                .ingest
                .as_ref()
                .and_then(|ingest| ingest.cursor.as_ref()),
        ) {
            // The server numbers this mailbox afresh: where the survey resumed from means
            // nothing in it, and every UID held is a different message. Only a whole listing
            // can say what is there.
            survey = Survey::Whole;
            surveyed = self.survey(mailbox, &survey, cancel).await?;
        }
        let Surveyed { ingest, listed } = surveyed;
        let mut held: Option<std::collections::HashSet<RemoteRef>> = None;
        if let Some(mut ingest) = ingest {
            let fresh = ingest.cursor.clone();
            // The backend cannot answer this: it is sans-I/O and has never seen what we stored.
            // It reports what the server said; comparing that against the last sync is the
            // runtime's job, and getting it wrong means every stored UID addresses a different
            // message than we think it does.
            if let Some(fresh) = &fresh {
                ingest.validity = UidValidity::between(state.cursor.as_ref(), fresh);
            }
            // A survey that found nothing we do not hold, and left the cursor where it was, has
            // nothing to write.
            let mut nothing = false;
            if may_have_found_nothing(&survey, &fresh, &state.cursor) {
                let refs: std::collections::HashSet<RemoteRef> = self
                    .read(async |read| remote::held_in(read, mailbox).await)
                    .await?
                    .into_iter()
                    .collect();
                nothing = all_held(&listed, &refs);
                held = Some(refs);
            }
            if !nothing {
                self.ingest(*ingest, now).await?;
            }
        }

        // What to fetch comes from the SERVER'S listing, not from the store. On a first sync
        // the store knows nothing, so asking it what is missing returns an empty list and the
        // pass fetches nothing — silently, with no error. Only an end-to-end test caught that.
        //
        // The ordering decision lives here rather than in the backend, because it is a product
        // judgement about what the user sees first, not a protocol fact.
        let mut wanted = listed;
        if wanted.is_empty() {
            // A protocol that cannot enumerate up front: fall back to what we already hold,
            // which the store hands back newest first.
            let first;
            (wanted, first) = self.unfetched(mailbox, budget as u32, now).await?;
            by_band(&mut wanted[first..]);
        } else {
            // Minus what is already mapped: re-downloading every header in the mailbox on every
            // pass was 2372 `TOP` commands every five minutes, against a campus server, for mail
            // already on disk.
            //
            // A message whose header is stored but whose body is not is *not* wanted here;
            // `fetch_bodies` asks `unfetched` for those, which is the question it answers.
            let held = match held {
                Some(held) => held,
                None => self
                    .read(async |read| remote::held_in(read, mailbox).await)
                    .await?
                    .into_iter()
                    .collect(),
            };
            // And minus what could not be read when it was last asked for, which would be asked
            // for again now, and fail the same way.
            let resting: std::collections::HashSet<RemoteRef> = self
                .read(async |read| {
                    remote::unreadable::since(read, mailbox, resting_since(now)).await
                })
                .await?
                .into_iter()
                .collect();
            wanted = headers_wanted(wanted, &held, &resting);
        }

        for band in BANDS {
            // The band goes in slices, each kept before the next is asked for, so the list grows
            // as the pass goes rather than jumping when it ends. A slice stored is stored: the
            // cursor never moves here (the ingest carries none), so a pass that stops after one
            // leaves the rest wanted, and the next survey lists them again.
            loop {
                let left = budget.saturating_sub(report.headers_fetched);
                let batch = header_batch(&wanted, band, header_slice(report.headers_fetched, left));
                if batch.is_empty() {
                    break;
                }
                if cancel.is_cancelled() {
                    return Ok(report);
                }
                // One operation for the slice, on one connection. A per-message operation
                // would need a connection each, because a session consumes the greeting once.
                match self
                    .run(
                        ProtoOp::FetchHeaders {
                            remotes: batch.clone(),
                        },
                        cancel,
                    )
                    .await
                {
                    Ok(ProtoOutcome::Fetched {
                        items,
                        flags,
                        flag_colors,
                        label_names,
                    }) => {
                        report.headers_fetched += items.len();
                        // What the survey said each weighs, before the headers say nothing of it.
                        let sizes: Vec<(RemoteRef, u64)> = wanted
                            .iter()
                            .filter(|(remote, _)| batch.contains(remote))
                            .cloned()
                            .collect();
                        let said = Said {
                            flags,
                            flag_colors,
                            label_names,
                        };
                        let stored = match self.absorb_headers(mailbox, items, said, now).await {
                            Ok(stored) => stored,
                            Err(e) if report.stopped_by(&e) => return Ok(report),
                            Err(e) => return Err(e),
                        };
                        report.unreadable(mailbox, stored.unreadable);
                        self.write(async |write| {
                            remote::unreadable::mark(write, &self.account, &stored.skipped, now)
                                .await
                        })
                        .await?;
                        report.arrived.extend(first_stored(&stored.patch));
                        self.keep_server_sizes(sizes).await?;
                    }
                    Ok(_) => {}
                    Err(RuntimeError::Cancelled) => return Ok(report),
                    Err(e) => {
                        report.needs_attention.push(e.to_string());
                        return Ok(report);
                    }
                }
                // Remove what this slice covered, so the next does not refetch it.
                wanted.retain(|(remote, _)| !batch.contains(remote));
            }
        }
        // Every message the server listed is held now, so a message it moved here without
        // saying where would have been found by this sync. One the budget stopped short of is
        // not counted: the message may be among the rest.
        if wanted.is_empty() {
            self.synced.push(mailbox.path.clone());
            self.mark_held(mailbox).await?;
        }
        Ok(report)
    }

    /// What the store holds of `mailbox` that a survey of it is decided over.
    async fn mailbox_state(&self, mailbox: &MailboxRef) -> Result<MailboxState, RuntimeError> {
        Ok(self
            .read(async |read| {
                Ok(MailboxState {
                    held_through: sync::held_through(read, mailbox).await?,
                    cursor: sync::cursor(read, mailbox).await?,
                    expunges_swept: sync::swept(read, mailbox).await?.expunges,
                })
            })
            .await?)
    }

    /// Ask `mailbox` what it holds, the way `survey` says, and take what the backend listed.
    async fn survey(
        &mut self,
        mailbox: &MailboxRef,
        survey: &Survey,
        cancel: &CancellationToken,
    ) -> Result<Surveyed, RuntimeError> {
        let outcome = self
            .run(
                ProtoOp::FetchEnvelopes {
                    mailbox: mailbox.clone(),
                    since: survey.since(),
                },
                cancel,
            )
            .await?;
        Ok(Surveyed {
            ingest: match outcome {
                ProtoOutcome::Ingested(ingest) => Some(ingest),
                _ => None,
            },
            listed: self.surveyed(),
        })
    }

    /// Everything the last survey listed is held now: the next one need only ask for what comes
    /// after it. Only where the server numbers messages the way an IMAP server does.
    async fn mark_held(&self, mailbox: &MailboxRef) -> Result<(), RuntimeError> {
        // The cursor here is the one the survey just wrote, or the one a pass that found nothing
        // new left alone; neither has moved on since, so what it names is what was listed.
        self.write(async |write| {
            let cursor = sync::cursor(write, mailbox).await?;
            let held = sync::held_through(write, mailbox).await?;
            match held_mark(&cursor, &held) {
                Some(through) => sync::mark_held_through(write, mailbox, &through).await,
                None => Ok(()),
            }
        })
        .await?;
        Ok(())
    }

    /// Keep the sizes a survey gave for messages whose headers are now held, so `larger:` and
    /// `smaller:` find a message by the size the server says before its body is fetched. A size
    /// of 0 is the survey not knowing (POP3 without `LIST`, a server that left it out), not an
    /// empty message, and is not kept.
    async fn keep_server_sizes(&self, sizes: Vec<(RemoteRef, u64)>) -> Result<(), RuntimeError> {
        let known: std::collections::HashMap<RemoteRef, u64> = sizes
            .into_iter()
            .filter(|(_, size)| *size > 0 && *size != u64::MAX)
            .collect();
        if known.is_empty() {
            return Ok(());
        }
        let remotes: Vec<RemoteRef> = known.keys().cloned().collect();
        self.write(async |write| {
            let sized: Vec<(mail_domain::MessageId, u64)> =
                remote::held_at(write, &self.account, &remotes)
                    .await?
                    .into_iter()
                    .filter_map(|(remote, message)| {
                        known.get(&remote).map(|size| (message, *size))
                    })
                    .collect();
            message::hold_server_sizes(write, &sized).await
        })
        .await?;
        Ok(())
    }

    /// Keep the headers a `FetchHeaders` brought from `mailbox`, and what the server said of
    /// each message's state with them. The patch's upserts are the messages new to the account ([`first_stored`]);
    /// beside it, how many of the headers were not a message at all.
    ///
    /// The one way headers are kept, whether a sync or a search of the server fetched them.
    pub(crate) async fn absorb_headers(
        &self,
        mailbox: &MailboxRef,
        items: Vec<(RemoteRef, Vec<u8>)>,
        said: Said,
        now: Timestamp,
    ) -> Result<crate::runtime::assemble::Absorbed, RuntimeError> {
        let arrivals = items
            .into_iter()
            .map(|(remote, raw)| crate::runtime::assemble::Arrival { remote, raw })
            .collect::<Vec<_>>();
        // Headers only: Body::Absent says the body has not arrived, rather than storing an empty
        // message that looks complete.
        let stored = crate::runtime::assemble::absorb_counted(
            &self.store,
            self.account.clone(),
            crate::runtime::assemble::Destination {
                mailbox: mailbox.clone(),
                role: self.role_of(mailbox),
            },
            // No cursor: this batch fetched a list it was handed and never asked the server what
            // exists.
            None,
            arrivals,
            true,
            now,
        )
        .await?;
        // The server's own view of these messages, which arrived on the same FETCH. Applied
        // after absorbing, because a flag needs a message to sit on, and through `Ingest`
        // because that is the path the sweep already uses. Without it every message is built
        // unread and only a later sweep can correct it — which on a CONDSTORE server never
        // revisits old mail, so anything found by backfill stayed unread for ever.
        //
        // The colours and the keyword labels came on the same FETCH, for the same reason.
        if !said.flags.is_empty() || !said.flag_colors.is_empty() || !said.label_names.is_empty() {
            let flags = self
                .ingest(
                    mail_domain::Ingest {
                        mailbox: mailbox.clone(),
                        validity: mail_domain::UidValidity::Same,
                        cursor: None,
                        messages: Vec::new(),
                        flags: said.flags,
                        flag_colors: said.flag_colors,
                        labels: Vec::new(),
                        label_names: said.label_names,
                        provider_threads: Vec::new(),
                        gone: Vec::new(),
                    },
                    now,
                )
                .await;
            if let Err(RuntimeError::Ingest(mut error)) = flags {
                // The messages are stored; only their flags are not. Say so, so they are
                // not lost to the pass that reports what arrived.
                error.written.patch.changes = stored
                    .patch
                    .changes
                    .into_iter()
                    .chain(error.written.patch.changes)
                    .collect();
                return Err(RuntimeError::Ingest(error));
            }
            flags?;
        }
        Ok(stored)
    }

    /// [`Self::sync`] for an account read through Microsoft Graph: one folder's delta.
    ///
    /// The delta is the survey, the header fetch and the flag sweep at once. What it says is
    /// stored in the order that keeps a crash harmless: a reset first, where Graph asked for one;
    /// then the messages new to this folder, from the headers the delta wrote; then flags,
    /// removals and the cursor, last, so the place a later pass resumes from is never ahead of
    /// what is stored.
    async fn sync_graph(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        let since = match self
            .read(async |read| sync::cursor(read, mailbox).await)
            .await?
        {
            Some(cursor @ SyncCursor::Graph { .. }) => FetchSince::After { cursor },
            _ => FetchSince::Beginning,
        };
        if let Some(reader) = self.graph.as_mut() {
            reader.limit(budget);
        }
        let outcome = self
            .run(
                ProtoOp::FetchEnvelopes {
                    mailbox: mailbox.clone(),
                    since,
                },
                cancel,
            )
            .await?;
        let ProtoOutcome::Ingested(ingest) = outcome else {
            return Ok(report);
        };
        let mut ingest = *ingest;
        let arrivals = self
            .graph
            .as_mut()
            .map(|reader| reader.take_arrivals())
            // no Graph reader has no arrivals
            .unwrap_or_default();

        if ingest.validity == UidValidity::Reset {
            self.ingest(
                mail_domain::Ingest {
                    mailbox: mailbox.clone(),
                    validity: UidValidity::Reset,
                    cursor: None,
                    messages: Vec::new(),
                    flags: Vec::new(),
                    flag_colors: Vec::new(),
                    labels: Vec::new(),
                    label_names: Vec::new(),
                    provider_threads: Vec::new(),
                    gone: Vec::new(),
                },
                now,
            )
            .await?;
            ingest.validity = UidValidity::Same;
        }

        // A message already mapped here arrived again because something about it changed: its
        // flags, which the ingest below applies. Only the rest are new to this folder.
        let held: std::collections::HashSet<RemoteRef> = self
            .read(async |read| remote::held_in(read, mailbox).await)
            .await?
            .into_iter()
            .collect();
        let new: Vec<crate::runtime::assemble::Arrival> = arrivals
            .into_iter()
            .filter(|(remote, _)| !held.contains(remote))
            .map(|(remote, raw)| crate::runtime::assemble::Arrival { remote, raw })
            .collect();
        if !new.is_empty() {
            report.headers_fetched += new.len();
            let stored = match crate::runtime::assemble::absorb_counted(
                &self.store,
                self.account.clone(),
                crate::runtime::assemble::Destination {
                    mailbox: mailbox.clone(),
                    role: self.role_of(mailbox),
                },
                None,
                new,
                true,
                now,
            )
            .await
            {
                Ok(stored) => stored,
                Err(e) if report.stopped_by(&e) => return Ok(report),
                Err(e) => return Err(e),
            };
            report.unreadable(mailbox, stored.unreadable);
            report.arrived.extend(first_stored(&stored.patch));
        }
        // A delta that said nothing, and left the cursor where it was, has nothing to write.
        let nothing = ingest.messages.is_empty()
            && ingest.flags.is_empty()
            && ingest.flag_colors.is_empty()
            && ingest.labels.is_empty()
            && ingest.label_names.is_empty()
            && ingest.provider_threads.is_empty()
            && ingest.gone.is_empty()
            && ingest.cursor
                == self
                    .read(async |read| sync::cursor(read, mailbox).await)
                    .await?;
        if !nothing {
            self.ingest(ingest, now).await?;
        }
        Ok(report)
    }

    /// Fetch bodies for messages we hold headers for, smallest band first.
    ///
    /// Separate from [`AccountEngine::sync`] so a caller can show a usable inbox after the
    /// header pass and fetch bodies behind it — which is the entire reason for splitting the
    /// two on a maildrop where ninety per cent of messages are ten per cent of the bytes.
    pub async fn fetch_bodies(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        let (mut wanted, first) = self.unfetched(mailbox, budget as u32, now).await?;
        by_band(&mut wanted[first..]);
        wanted.truncate(budget);
        // What the window is showing, all of it, before the rest: within one group a large
        // message is fetched by part ahead of the small ones, and a large one from the backlog
        // must not keep a small one the window waits on waiting.
        let rest = wanted.split_off(first.min(wanted.len()));
        for group in [wanted, rest] {
            if !group.is_empty()
                && !self
                    .fetch_group(group, mailbox, cancel, now, &mut report)
                    .await?
            {
                break;
            }
        }
        Ok(report)
    }

    /// Fetch the bodies of `wanted`: the large ones by part, then the rest whole. Whether to go
    /// on with the next group.
    async fn fetch_group(
        &mut self,
        wanted: Vec<(RemoteRef, u64)>,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<bool, RuntimeError> {
        // A size of `u64::MAX` is "unknown", not "enormous": no survey this session. Those are
        // fetched whole, as everything was before large messages were fetched by part.
        let (parted, whole): (Vec<_>, Vec<_>) = wanted.into_iter().partition(|(remote, size)| {
            matches!(remote, RemoteRef::Imap { .. }) && *size != u64::MAX && *size > PARTED_ABOVE
        });
        let mut batch: Vec<RemoteRef> = whole.into_iter().map(|(remote, _)| remote).collect();
        if !parted.is_empty() {
            let parted = parted.into_iter().map(|(remote, _)| remote).collect();
            match self
                .fetch_parted(parted, mailbox, cancel, now, report)
                .await
            {
                Ok(leftover) => batch.extend(leftover),
                Err(RuntimeError::Cancelled) => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        if batch.is_empty() {
            return Ok(true);
        }
        // Graph fetches one body per request, so a batch is fetched a few at a time and a failure
        // loses only the few in hand; a session fetches its whole batch in one command.
        if self.graph.is_some() {
            for chunk in batch.chunks(GRAPH_BODIES) {
                if !self
                    .fetch_body_batch(chunk.to_vec(), mailbox, cancel, now, report)
                    .await?
                {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        self.fetch_body_batch(batch, mailbox, cancel, now, report)
            .await
    }

    /// Fetch one batch of whole bodies and store them. Whether to go on with the next.
    async fn fetch_body_batch(
        &mut self,
        batch: Vec<RemoteRef>,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<bool, RuntimeError> {
        match self
            .run(ProtoOp::FetchBody { remotes: batch }, cancel)
            .await
        {
            // Bodies carry flags too, but the header fetch has already recorded them and a
            // body batch is a subset; ignored rather than applied twice.
            Ok(ProtoOutcome::Fetched { items, .. }) => {
                let (stored, skipped) = self.store_bodies(items, mailbox, now).await?;
                report.bodies_fetched += stored;
                report.unreadable(mailbox, skipped.len());
                self.write(async |write| {
                    remote::unreadable::mark(write, &self.account, &skipped, now).await
                })
                .await?;
            }
            Ok(_) => {}
            Err(RuntimeError::Cancelled) => return Ok(false),
            Err(e) => {
                report.saw(&e.retry());
                report.needs_attention.push(e.to_string());
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Store whole messages fetched from `mailbox`. How many, and which of them could not be
    /// read as messages.
    async fn store_bodies(
        &self,
        items: Vec<(RemoteRef, Vec<u8>)>,
        mailbox: &MailboxRef,
        now: Timestamp,
    ) -> Result<(usize, Vec<RemoteRef>), RuntimeError> {
        let arrivals = items
            .into_iter()
            .map(|(remote, raw)| crate::runtime::assemble::Arrival { remote, raw })
            .collect::<Vec<_>>();
        let count = arrivals.len();
        let stored = crate::runtime::assemble::absorb_counted(
            &self.store,
            self.account.clone(),
            crate::runtime::assemble::Destination {
                mailbox: mailbox.clone(),
                role: self.role_of(mailbox),
            },
            None,
            arrivals,
            false,
            now,
        )
        .await?;
        Ok((count, stored.skipped))
    }

    /// Fetch one message's body now, whole, and store it.
    ///
    /// What the reader asks for when it opens a message a sync has not yet reached. Unlike
    /// [`AccountEngine::fetch_bodies`] a failure is returned, not folded into a report: someone
    /// is waiting on this one message and has to be told why it did not come. Over IMAP and
    /// Graph, which address a message by its own reference; POP3 numbers messages within a
    /// survey that a single fetch has not taken.
    pub async fn fetch_body(
        &mut self,
        message: MessageId,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let graph = self.graph.is_some();
        let (remote, path) = self
            .read(async |read| remote::addresses_of(read, message).await)
            .await?
            .into_iter()
            .find_map(|remote| match &remote {
                RemoteRef::Graph { mailbox, .. } if graph => {
                    Some((remote.clone(), mailbox.clone()))
                }
                RemoteRef::Imap { mailbox, .. } if !graph => {
                    Some((remote.clone(), mailbox.clone()))
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeError::Proto(mail_proto::ProtoError::Unsupported(
                    "fetching a message that has no address this account can read".to_owned(),
                ))
            })?;
        let mailbox = MailboxRef {
            account: self.account.clone(),
            path,
        };
        let outcome = self
            .run(
                ProtoOp::FetchBody {
                    remotes: vec![remote],
                },
                cancel,
            )
            .await?;
        let ProtoOutcome::Fetched { items, .. } = outcome else {
            return Err(RuntimeError::Proto(mail_proto::ProtoError::Malformed(
                "a body fetch answered with something else".to_owned(),
            )));
        };
        // One message asked for: unreadable bytes are logged where they were skipped, and the window that
        // asked shows the message as it was.
        if self.store_bodies(items, &mailbox, now).await?.0 == 0 {
            return Err(RuntimeError::Proto(mail_proto::ProtoError::Refused {
                kind: mail_proto::machine::Refusal::Permanent,
                text: "the server no longer has that message".to_owned(),
            }));
        }
        Ok(())
    }

    /// Fetch large messages as their text and structure, leaving attachments on the server.
    ///
    /// Returns what could not be done that way, for the caller to fetch whole — which is always
    /// correct, only slower. That covers a server that fails to produce a structure (some crash
    /// doing it), a message that is not multipart and so has nothing to leave
    /// behind, and any section that did not come back.
    async fn fetch_parted(
        &mut self,
        remotes: Vec<RemoteRef>,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<Vec<RemoteRef>, RuntimeError> {
        let trees = match self
            .run(
                ProtoOp::FetchStructure {
                    remotes: remotes.clone(),
                },
                cancel,
            )
            .await
        {
            Ok(ProtoOutcome::Structures(trees)) => trees,
            Err(RuntimeError::Cancelled) => return Err(RuntimeError::Cancelled),
            Ok(_) | Err(_) => return Ok(remotes),
        };
        let mut whole: Vec<RemoteRef> = remotes
            .into_iter()
            .filter(|r| !trees.iter().any(|(described, _)| described == r))
            .collect();
        for (remote, tree) in trees {
            let Some(sections) = mail_domain::mime::sections_for(&tree, &keep_now) else {
                whole.push(remote);
                continue;
            };
            let parts = match self
                .run(
                    ProtoOp::FetchSections {
                        remote: remote.clone(),
                        sections,
                    },
                    cancel,
                )
                .await
            {
                Ok(ProtoOutcome::Sections { parts, .. }) => parts,
                Err(RuntimeError::Cancelled) => return Err(RuntimeError::Cancelled),
                Ok(_) | Err(_) => {
                    whole.push(remote);
                    continue;
                }
            };
            let fetched: std::collections::HashMap<String, Vec<u8>> = parts.into_iter().collect();
            let Some(raw) = mail_domain::mime::reconstruct(&tree, &fetched) else {
                whole.push(remote);
                continue;
            };
            crate::runtime::assemble::absorb_rebuilt_into(
                &self.store,
                self.account.clone(),
                crate::runtime::assemble::Destination {
                    mailbox: mailbox.clone(),
                    role: self.role_of(mailbox),
                },
                vec![crate::runtime::assemble::Arrival { remote, raw }],
                now,
            )
            .await?;
            report.bodies_fetched += 1;
        }
        Ok(whole)
    }

    /// Fetch attachments that earlier passes left on the server, for an account kept offline in
    /// full: smallest first, so the largest come last, within `budget`.
    ///
    /// The rebuilt message stays as it was stored: each part is fetched and held exactly
    /// as opening it would ([`AccountEngine::fetch_part`]). A part the server will not give is
    /// named and passed over, so one bad part cannot hold the rest back pass after pass; a
    /// refused sign-in, a rate limit or a dropped connection ends the step, since every part
    /// after it would meet the same.
    pub async fn fetch_remote_parts(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        budget: PartBudget,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        let wanted = self
            .read(async |read| message::remote_parts_in(read, mailbox, budget.parts).await)
            .await?;
        for part in budget.take(wanted) {
            match self.fetch_part(part.message, &part.section, cancel).await {
                Ok(_) => report.parts_fetched += 1,
                Err(RuntimeError::Cancelled) => break,
                Err(e) => {
                    let retry = e.retry();
                    report.saw(&retry);
                    report.needs_attention.push(format!(
                        "{}: part {} of a message: {e}",
                        mailbox.path, part.section
                    ));
                    if !matches!(retry, Retry::Fatal) {
                        break;
                    }
                }
            }
        }
        Ok(report)
    }

    /// Download one attachment a sync left on the server, and record it as held.
    ///
    /// The one place a part is fetched on its own: when the user opens or saves it. Its headers
    /// come with it, because they say how the bytes are encoded.
    pub async fn fetch_part(
        &mut self,
        message: MessageId,
        section: &mail_domain::Section,
        cancel: &CancellationToken,
    ) -> Result<BlobHash, RuntimeError> {
        let remote = self
            .read(async |read| remote::addresses_of(read, message).await)
            .await?
            .into_iter()
            .find(|r| matches!(r, RemoteRef::Imap { .. }))
            .ok_or_else(|| {
                RuntimeError::Proto(mail_proto::ProtoError::Unsupported(
                    "fetching part of a message that has no IMAP address".to_owned(),
                ))
            })?;
        let Some(header) = section.mime() else {
            return Err(RuntimeError::Proto(mail_proto::ProtoError::Malformed(
                format!(
                    "{:?} is not a part with headers of its own",
                    section.as_str()
                ),
            )));
        };
        let outcome = self
            .run(
                ProtoOp::FetchSections {
                    remote,
                    sections: vec![header.clone(), section.clone()],
                },
                cancel,
            )
            .await?;
        let ProtoOutcome::Sections { parts, .. } = outcome else {
            return Err(RuntimeError::Proto(mail_proto::ProtoError::Malformed(
                "a section fetch answered with something else".to_owned(),
            )));
        };
        let find = |name: &str| {
            parts
                .iter()
                .find(|(s, _)| s == name)
                .map(|(_, bytes)| bytes.as_slice())
        };
        let (Some(mime), Some(content)) = (find(header.as_str()), find(section.as_str())) else {
            return Err(RuntimeError::Proto(mail_proto::ProtoError::Malformed(
                format!("the server did not send section {section} and its headers"),
            )));
        };
        let bytes = crate::runtime::reading::decode_part(mime, content);
        let blob = self
            .write(async |write| {
                let blob = mail_store::blob::put(write, &bytes).await?;
                message::hold_part(write, message, section, blob, bytes.len() as u64).await?;
                Ok(blob)
            })
            .await?;
        Ok(blob)
    }

    /// Which role a folder serves on this account.
    ///
    /// From the capabilities the last `LIST (SPECIAL-USE)` wrote down; see
    /// [`mail_domain::FolderRoles::filed_as`]. POP3's one mailbox is `INBOX` by construction.
    ///
    /// A folder with no role used to fall back to `Inbox`, which was harmless while only the
    /// inbox and Sent were fetched and would have listed every user folder's mail in the inbox
    /// the day they were. It is `Archive` now: kept, and out of the inbox.
    fn role_of(&self, mailbox: &MailboxRef) -> MailboxRole {
        self.caps().folders.filed_as(&mailbox.path)
    }

    /// Run whichever scheduled sweeps are due.
    ///
    /// Separate from [`AccountEngine::sync`] because these answer different questions on
    /// different clocks, and because both must run even when the account is idle — an idle
    /// account is exactly the one whose mail is being read on another device.
    pub async fn sweep(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        // Graph's delta already said what changed and what left, in the same pass's sync.
        if self.graph.is_some() {
            return Ok(report);
        }

        // From the store and not from this engine: an engine lives for one pass, and what it
        // remembered was always nothing, so every pass swept everything.
        let swept = self
            .read(async |read| sync::swept(read, mailbox).await)
            .await?;

        if due(swept.flags, self.cadence.flags, now) {
            // No modseq means a full flag fetch: either the server has no CONDSTORE, or its
            // HIGHESTMODSEQ was seen not to advance, which Dovecot 2.0.18 did while EXISTS
            // climbed. Trusting a frozen modseq would mean never seeing another flag change.
            let since_modseq = self.trusted_modseq(mailbox).await;
            match self
                .run(
                    ProtoOp::FetchFlags {
                        mailbox: mailbox.clone(),
                        since_modseq,
                    },
                    cancel,
                )
                .await
            {
                Ok(ProtoOutcome::Ingested(ingest)) => {
                    self.ingest(*ingest, now).await?;
                    self.write(async |write| sync::mark_flags_swept(write, mailbox, now).await)
                        .await?;
                }
                Ok(_) => {
                    self.write(async |write| sync::mark_flags_swept(write, mailbox, now).await)
                        .await?;
                }
                Err(RuntimeError::Cancelled) => return Ok(report),
                Err(e) => report.needs_attention.push(e.to_string()),
            }
        }

        if due(swept.expunges, self.cadence.expunges, now) {
            let since = self.resync_from(mailbox).await;
            match self
                .run(
                    ProtoOp::ListRemote {
                        mailbox: mailbox.clone(),
                        since,
                    },
                    cancel,
                )
                .await
            {
                Ok(ProtoOutcome::Resynced {
                    mut ingest,
                    vanished,
                }) => {
                    // The server named what vanished, so there is no listing to diff — and
                    // diffing anyway would find every message missing from a response that
                    // lists none. Only UIDs held here can be gone; the ranges are as wide as the
                    // server cared to make them.
                    ingest.gone = self
                        .read(async |read| remote::held_in(read, mailbox).await)
                        .await?
                        .into_iter()
                        .filter(|held| match (held, since) {
                            (
                                RemoteRef::Imap {
                                    uidvalidity, uid, ..
                                },
                                Some(since),
                            ) => {
                                *uidvalidity == since.uidvalidity
                                    && vanished.iter().any(|&(lo, hi)| (lo..=hi).contains(uid))
                            }
                            _ => false,
                        })
                        .collect();
                    self.ingest(*ingest, now).await?;
                    self.write(async |write| sync::mark_expunges_swept(write, mailbox, now).await)
                        .await?;
                }
                Ok(ProtoOutcome::Ingested(mut ingest)) => {
                    // The backend can only say what still exists. What we *hold* is the store's
                    // knowledge, so the diff happens here — and without it `gone` was always
                    // empty and a message deleted on another device never disappeared.
                    ingest.gone = self.vanished(mailbox).await?;
                    self.ingest(*ingest, now).await?;
                    self.write(async |write| sync::mark_expunges_swept(write, mailbox, now).await)
                        .await?;
                }
                Ok(_) => {
                    self.write(async |write| sync::mark_expunges_swept(write, mailbox, now).await)
                        .await?;
                }
                Err(RuntimeError::Cancelled) => return Ok(report),
                Err(e) => report.needs_attention.push(e.to_string()),
            }
        }

        Ok(report)
    }

    /// Remote addresses we hold that the server's listing no longer mentions.
    ///
    /// The server's answer is authoritative about existence and says nothing about identity, so
    /// this compares addresses, not messages. A message still present under another mailbox's
    /// UID keeps that row; only the mapping in *this* mailbox goes.
    ///
    /// An empty listing is a real answer — an emptied mailbox — and not a failure to parse, so
    /// it is allowed to expunge everything. That is the one case worth being sure about, since
    /// the alternative reading would delete a user's mail on a malformed response.
    async fn vanished(&self, mailbox: &MailboxRef) -> Result<Vec<RemoteRef>, RuntimeError> {
        let still_there: std::collections::HashSet<RemoteRef> = self
            .backend
            .surveyed()
            .into_iter()
            .map(|(remote, _)| remote)
            .collect();
        Ok(self
            .read(async |read| remote::held_in(read, mailbox).await)
            .await?
            .into_iter()
            .filter(|held| !still_there.contains(held))
            .collect())
    }

    /// The state to `QRESYNC` from, or `None` for a full listing.
    ///
    /// The same trust as [`Self::trusted_modseq`] — a modseq the server gave us and nobody has
    /// withdrawn — plus the server offering `QRESYNC`, and the UIDVALIDITY the modseq belongs to.
    async fn resync_from(&self, mailbox: &MailboxRef) -> Option<Resync> {
        if self.caps().condstore != Condstore::Qresync {
            return None;
        }
        let modseq = self.trusted_modseq(mailbox).await?;
        match self.read(async |read| sync::cursor(read, mailbox).await).await {
            Ok(Some(SyncCursor::Imap { uidvalidity, .. })) => Some(Resync {
                uidvalidity,
                modseq,
            }),
            _ => None,
        }
    }

    /// A modseq worth fetching from, or `None` to fetch every flag.
    ///
    /// Three things must all hold, and any one of them failing means a full flag fetch:
    ///
    /// 1. The server advertises `CONDSTORE`. Sending `CHANGEDSINCE` to one that does not is a
    ///    protocol error, not a graceful degradation.
    /// 2. A cursor exists for this mailbox, carrying a `HIGHESTMODSEQ` the server gave us.
    /// 3. That modseq is non-zero. Zero is what this code records when the server said nothing,
    ///    and `CHANGEDSINCE 0` asks for everything anyway — more slowly, over a syntax the
    ///    server may reject.
    ///
    /// Deliberately *not* checking that the modseq advanced since last time. Dovecot 2.0.18
    /// froze `HIGHESTMODSEQ` at 1 while `EXISTS` climbed, and the defence against that belongs
    /// where it already is — withdrawing `CONDSTORE` from the account's capabilities — not in a
    /// second, quieter rule here that would make the two disagree.
    async fn trusted_modseq(&self, mailbox: &MailboxRef) -> Option<u64> {
        if !self.caps().condstore.changedsince() {
            return None;
        }
        match self.read(async |read| sync::cursor(read, mailbox).await).await {
            Ok(Some(SyncCursor::Imap { modseq, .. })) => modseq.filter(|m| *m > 0),
            // A POP cursor has no modseq, and a mailbox never synced has no cursor. Neither is
            // an error: both mean "fetch every flag", which is what `None` says.
            _ => None,
        }
    }

    /// Messages we hold headers for but no body, paired with a size where one is known.
    ///
    /// The store answers which; the backend's survey answers how big. Sizes come from POP3's
    /// `LIST`, which gives exact octets before any fetch — that is what makes size-banded
    /// ordering possible, and it is a bigger lever than `TOP` on a real maildrop where 90% of
    /// messages are 10% of the bytes.
    ///
    /// A message with no size lands in the last band rather than the first: fetching something
    /// of unknown length ahead of a known-small one is the wrong bet.
    ///
    /// Only this mailbox's. A fetch selects one mailbox and names UIDs in it, and the account's
    /// whole backlog put the inbox's body pass to asking `INBOX` for UIDs that belonged to Sent.
    ///
    /// The conversations the window is showing come first (`wanted`), and the count of those at
    /// the front is returned beside the list: the caller bands only what follows them, since
    /// what the person is looking at is wanted whatever its size. A message the window is
    /// fetching for itself is left out, so the two do not fetch one body twice.
    async fn unfetched(
        &self,
        mailbox: &MailboxRef,
        limit: u32,
        now: Timestamp,
    ) -> Result<(Vec<(RemoteRef, u64)>, usize), RuntimeError> {
        let (resting, wanted, backlog) = self
            .read(async |read| {
                // Those that could not be read when last asked for.
                let resting: std::collections::HashSet<RemoteRef> =
                    remote::unreadable::since(read, mailbox, resting_since(now))
                        .await?
                        .into_iter()
                        .collect();
                let wanted = self.wanted(read).await?;
                let asked = decide::backlog_asked(limit, &resting);
                let found =
                    message::unfetched_in_threads(read, &mailbox.account, &wanted.asked, asked)
                        .await?;
                let ids: Vec<MessageId> = found.iter().map(|(_, message)| *message).collect();
                let at: std::collections::HashMap<MessageId, RemoteRef> =
                    remote::addresses_in(read, mailbox, &ids)
                        .await?
                        .into_iter()
                        .collect();
                let backlog = Backlog {
                    // A wanted message with no address in this mailbox is not this pass's to fetch.
                    hinted: found
                        .into_iter()
                        .filter_map(|(thread, message)| {
                            at.get(&message).map(|remote| (thread, remote.clone()))
                        })
                        .collect(),
                    rest: remote::unfetched_in(read, mailbox, self.since, asked).await?,
                };
                Ok((resting, wanted, backlog))
            })
            .await?;
        let (order, first) = bodies_wanted(backlog, &wanted, &resting, limit);
        // Sizes from this session's survey. A message it did not cover — no survey yet, or a
        // protocol that cannot take one — is "size unknown" and sorts into the last band. A
        // survey that began where the last one ended did not list the older messages, whose
        // sizes the store kept when it did.
        let mut sizes: std::collections::HashMap<RemoteRef, u64> =
            self.surveyed().into_iter().collect();
        let unlisted: Vec<RemoteRef> = order
            .iter()
            .filter(|remote| !sizes.contains_key(*remote))
            .cloned()
            .collect();
        sizes.extend(
            self.read(async |read| {
                remote::server_sizes_at(read, &self.account, &unlisted).await
            })
            .await?,
        );
        Ok((sized(order, &sizes), first))
    }

    /// What the window is showing and fetching for itself: the one read of what it asked.
    async fn wanted(&self, reads: &mut impl mail_store::Reads) -> Result<Wanted, StoreError> {
        // A claim is the window's, made in whatever store it reads: one this store does not
        // hold — gone since, or never here — has no address, and is not this pass's to leave out,
        // and must not fail it.
        let taken = remote::addresses_of_each(reads, &self.wanted.claimed())
            .await?
            .into_iter()
            .map(|(_, remote)| remote)
            .collect();
        Ok(Wanted {
            asked: self.wanted.first(),
            taken,
        })
    }
}

impl AccountEngine<mail_proto::backend::Pop3Backend> {
    /// Remove the server's copies of `remotes` from a POP3 maildrop, for an account that removes
    /// them (`mail_logic::offline::Remove`), whose backend was built to
    /// ([`mail_proto::backend::ServerCopies::Removable`]). How many went.
    ///
    /// Only what the last survey listed: a copy it did not list is gone already. Each is let go
    /// of here first ([`remote::let_go_of`]), so the message stays held here alone, and the
    /// next survey, which will not list it, does not read it as deleted elsewhere. Should the
    /// server refuse, the next sync lists it again and finds the message it is by its identity.
    pub async fn remove_copies(
        &mut self,
        remotes: Vec<RemoteRef>,
        cancel: &CancellationToken,
    ) -> Result<usize, RuntimeError> {
        let listed: std::collections::HashSet<RemoteRef> = self
            .surveyed()
            .into_iter()
            .map(|(remote, _)| remote)
            .collect();
        let going: Vec<RemoteRef> = remotes
            .into_iter()
            .filter(|remote| listed.contains(remote))
            .collect();
        if going.is_empty() {
            return Ok(0);
        }
        self.write(async |write| remote::let_go_of(write, &self.account, &going).await)
            .await?;
        let count = going.len();
        self.run(ProtoOp::Destroy { remotes: going }, cancel)
            .await?;
        Ok(count)
    }
}

// Written by hand rather than derived: the plan holds the account's configuration and a
// backend holds a credential factory, so a derived Debug would either not compile or print more
// than it should. This prints what is useful for a log and nothing that is secret.
impl<B: Backend> std::fmt::Debug for AccountEngine<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountEngine")
            .field("account", &self.account)
            .field("address", &self.plan.address)
            .finish()
    }
}

/// Adapts a [`Backend`] to [`mail_proto::Machine`] so one drive loop serves both.
struct BackendMachine<'a, B: Backend> {
    backend: &'a mut B,
    op: Option<ProtoOp>,
}

impl<B: Backend> mail_proto::Machine for BackendMachine<'_, B> {
    type Out = ProtoOutcome;

    fn start(&mut self) -> mail_proto::Progress<ProtoOutcome> {
        match self.op.take() {
            Some(op) => self.backend.begin(op),
            None => mail_proto::Progress::Failed(mail_proto::ProtoError::Malformed(
                "an operation was started twice".to_owned(),
            )),
        }
    }

    fn feed(&mut self, ready: mail_proto::IoReady) -> mail_proto::Progress<ProtoOutcome> {
        self.backend.feed(ready)
    }
}

/// What a survey brought back: what to write, and every address it listed with a size where one
/// is known.
struct Surveyed {
    ingest: Option<Box<mail_domain::Ingest>>,
    listed: Vec<(RemoteRef, u64)>,
}

/// What a header fetch heard the server say about each message beside its headers: the parts
/// of [`ProtoOutcome::Fetched`] that are state rather than bytes.
pub(crate) struct Said {
    pub flags: Vec<(RemoteRef, mail_domain::ReadState, mail_domain::Star)>,
    pub flag_colors: Vec<(RemoteRef, mail_domain::Hue)>,
    pub label_names: Vec<(RemoteRef, Vec<String>)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> Timestamp {
        Timestamp::from_second(1_700_000_000 + secs).unwrap()
    }

    fn pop(uidl: &str, size: u64) -> (RemoteRef, u64) {
        (
            RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            size,
        )
    }

    fn uidls(wanted: &[(RemoteRef, u64)]) -> Vec<&str> {
        wanted
            .iter()
            .map(|(remote, _)| match remote {
                RemoteRef::Pop { uidl } => uidl.as_str(),
                RemoteRef::Imap { .. } | RemoteRef::Graph { .. } | RemoteRef::Jmap { .. } => {
                    unreachable!()
                }
            })
            .collect()
    }

    #[test]
    fn a_pass_stopped_part_way_ends_with_what_it_had_and_says_so() {
        let mut report = SyncReport::default();
        assert!(!report.stopped_by(&RuntimeError::Store(StoreError::Busy)));
        assert!(report.needs_attention.is_empty());
        let partial = RuntimeError::Ingest(crate::write::ChunkError {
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

    #[test]
    fn a_band_keeps_the_order_it_was_given() {
        // Newest first in, newest first out, even where the newer message is the larger.
        let mut wanted = vec![pop("new", 4_000), pop("old", 3_000)];
        by_band(&mut wanted);
        assert_eq!(uidls(&wanted), ["new", "old"]);
    }

    #[test]
    fn a_smaller_band_comes_first_however_old() {
        let mut wanted = vec![
            pop("new-huge", 5 * 1024 * 1024),
            pop("new-medium", 200 * 1024),
            pop("old-small", 1_000),
            pop("unknown", u64::MAX),
        ];
        by_band(&mut wanted);
        assert_eq!(
            uidls(&wanted),
            ["old-small", "new-medium", "new-huge", "unknown"]
        );
    }

    #[test]
    fn a_task_that_has_never_run_is_due() {
        // So a fresh account sweeps once immediately rather than waiting out a full interval
        // before it can notice anything changed elsewhere.
        assert!(due(None, Duration::from_secs(120), at(0)));
    }

    #[test]
    fn a_task_is_due_exactly_on_its_interval_not_after() {
        let last = Some(at(0));
        assert!(!due(last, Duration::from_secs(120), at(119)));
        assert!(due(last, Duration::from_secs(120), at(120)));
        assert!(due(last, Duration::from_secs(120), at(121)));
    }

    #[test]
    fn a_clock_that_went_backwards_does_not_make_everything_due() {
        // NTP corrections and suspend/resume both do this. Sweeping constantly because the
        // clock moved is worse than sweeping late.
        assert!(!due(Some(at(1000)), Duration::from_secs(120), at(0)));
    }

    #[test]
    fn the_three_intervals_are_ordered_by_what_they_cost() {
        let s = Cadence::default();
        assert!(
            s.flags < s.watch,
            "flag changes must be noticed sooner than a poll interval: reading mail on a phone \
             should show up in a couple of minutes"
        );
        assert!(
            s.expunges > s.watch,
            "the full address list is the most expensive sweep and the least urgent"
        );
    }

    #[test]
    fn a_part_budget_stops_at_its_count_or_its_bytes_and_always_takes_one() {
        let part = |n: u128, size: u64| message::RemotePart {
            message: MessageId::from_uuid(uuid::Uuid::from_u128(n)),
            section: "2".parse().unwrap(),
            size,
        };
        let sizes = |parts: Vec<message::RemotePart>| -> Vec<u64> {
            parts.into_iter().map(|p| p.size).collect()
        };
        let wanted = vec![part(1, 10), part(2, 20), part(3, 30), part(4, 40)];
        const CASES: &[(u32, u64, &[u64])] = &[
            (10, 1_000, &[10, 20, 30, 40]),
            (2, 1_000, &[10, 20]),
            (10, 60, &[10, 20, 30]),
            (10, 59, &[10, 20]),
            // A part larger than the whole byte bound is still fetched, alone.
            (10, 5, &[10]),
        ];
        for (parts, bytes, want) in CASES {
            let budget = PartBudget {
                parts: *parts,
                bytes: *bytes,
            };
            assert_eq!(sizes(budget.take(wanted.clone())), *want, "{budget:?}");
        }
    }
}
