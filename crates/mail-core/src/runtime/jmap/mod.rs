//! A JMAP account (RFC 8620, RFC 8621): sync, outbox and push, over HTTPS.
//!
//! # Why not an `AccountEngine<JmapBackend>`
//!
//! [`crate::runtime::AccountEngine`] drives a [`mail_proto::Backend`] over a [`crate::runtime::Transport`]: a TCP
//! socket, TLS, and a sans-I/O machine fed bytes. JMAP has no byte-level session to replay — it
//! is JSON over HTTP, and the HTTP is `reqwest`'s — so a backend would be an HTTP/1.1 client
//! written again inside `mail-proto`, which is the wrong trade. What *is* protocol is still pure
//! and still in `mail-proto` (`mail_proto::jmap`); this engine is the effectful half, the way
//! Graph sending is.
//!
//! What the store sees is the same as from any engine, and that is the part that matters:
//!
//! - messages arrive through [`crate::runtime::assemble`] from their real RFC 5322 bytes — headers first
//!   (the email's own header fields, raw), bodies behind — so search, threading, receipts and
//!   invitations read them exactly as they read IMAP mail;
//! - flags and labels arrive as an [`mail_domain::Ingest`], filing through
//!   [`crate::write::refile`], deletions as `gone`;
//! - the cursor is a [`SyncCursor::Jmap`] under the account's one mailbox, [`JMAP_ALL`];
//! - the outbox drains the same `ProtoOp`s, in order, with the same settle and undo rules;
//! - the wait between passes is push where the server offers it, raced against the outbox.
//!
//! # One mailbox, many memberships
//!
//! An email is one object in JMAP whatever mailboxes it sits in, and `Email/changes` reports
//! changes across all of them at once. So the account is synced as one mailbox, every address is
//! a [`RemoteRef::Jmap`] under [`JMAP_ALL`], and mailbox membership becomes what this client
//! already has for Gmail: a role (Inbox, Archive, Sent, Trash) from the mailboxes that have one,
//! and labels for those that do not.

mod client;
mod outbox;
mod push;
mod quota;
mod search;
mod sync;
mod vacation;

pub use client::{Auth, Client, find_session, safe_url};

use crate::net::NetError;
use crate::net::time::Clock;
use crate::runtime::error::UnusableCredential;
use crate::runtime::{RuntimeError, SyncReport};
use account_core::Credential;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    AccountCaps, AccountPlan, ArchiveMeans, Condstore, ConnectionBudget, ExpungeMeans, HttpAuth,
    Incoming, JMAP_ALL, JmapEmailId, MailboxRef, MailboxRole, MoveExt, RemoteRef, Retryable,
    ServerLabels, ServerThreads, Supported, SyncCursor, WatchMode,
};
use mail_proto::jmap::{Identity, Mailboxes};
use mail_store::Store;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// What to do with an email whose server gives no header fields to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whole {
    /// Download the whole message: a sync, which fetches bodies anyway.
    Download,
    /// Leave it on the server: a search, which never fetches a body.
    Never,
}

/// Most headers one pass fetches; the rest wait for the next, like an IMAP folder's.
pub const HEADERS_PER_PASS: usize = 200;
/// Most bodies one pass fetches.
pub const BODIES_PER_PASS: usize = 100;

/// Drives one JMAP account.
pub struct JmapEngine {
    account: AccountId,
    plan: AccountPlan,
    store: Arc<Store>,
    secrets: crate::secrets::Vault,
    http: reqwest::Client,
    /// The session, once fetched. Dropped when the server refuses the credential or says the
    /// session changed, so the next use fetches it again.
    client: Option<Client>,
    /// The mailbox list, kept between passes of a watch so an unchanged one is not refetched.
    mailboxes: Option<Mailboxes>,
    identities: Option<Vec<Identity>>,
    /// How often a waiting watch looks in the outbox for a send that has come due.
    outbox_every: Duration,
    /// What time it is and how a wait is timed: the program's, or a test's paused one.
    clock: Clock,
    /// What the window is about to read and fetching itself ([`JmapEngine::with_wanted`]).
    wanted: crate::runtime::wanted::Wanted,
}

impl std::fmt::Debug for JmapEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JmapEngine")
            .field("account", &self.account)
            .field("address", &self.plan.address)
            .finish_non_exhaustive()
    }
}

impl JmapEngine {
    pub fn new(
        account: AccountId,
        plan: AccountPlan,
        store: Arc<Store>,
        secrets: crate::secrets::Vault,
    ) -> Result<Self, RuntimeError> {
        Ok(Self {
            account,
            plan,
            store,
            secrets,
            http: crate::net::http::http_client()?,
            client: None,
            mailboxes: None,
            identities: None,
            outbox_every: Duration::from_secs(15),
            clock: Clock::system(),
            wanted: crate::runtime::wanted::Wanted::default(),
        })
    }

    /// Tell the time and time every wait by `clock`.
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// Fetch bodies in the order `wanted` says, and leave out what it says the window is
    /// fetching itself. An engine without it fetches in the ordinary order.
    pub fn with_wanted(mut self, wanted: crate::runtime::wanted::Wanted) -> Self {
        self.wanted = wanted;
        self
    }

    /// The one mailbox every address of this account is held under.
    pub fn mailbox(&self) -> MailboxRef {
        MailboxRef {
            account: self.account.clone(),
            path: JMAP_ALL.to_owned(),
        }
    }

    /// Where the session lives, from the plan.
    fn session_url(&self) -> Result<(&str, HttpAuth), RuntimeError> {
        match &self.plan.incoming {
            Incoming::Jmap { session, auth } => Ok((session.as_str(), *auth)),
            _ => Err(RuntimeError::Net(NetError::Unsupported(
                "not a JMAP account".to_owned(),
            ))),
        }
    }

    /// The credential, as the header the plan says it travels in.
    async fn auth(&self) -> Result<Auth, RuntimeError> {
        let (_, how) = self.session_url()?;
        let credential = self
            .secrets
            .get(&crate::secrets::Entry::new(
                &self.account,
                crate::secrets::Slot::IncomingPassword,
            ))
            .await?;
        Ok(match (credential, how) {
            (Credential::Password(password), HttpAuth::Basic) => Auth::Basic {
                username: self.plan.username(),
                password: password.expose().to_owned(),
            },
            (Credential::Password(token), HttpAuth::Bearer) => {
                Auth::Bearer(token.expose().to_owned())
            }
            (Credential::OAuth { access, .. }, _) => Auth::Bearer(access.expose().to_owned()),
            // A pasted JMAP API token is a bearer whatever the plan's header says: there is no
            // username to pair it with for Basic.
            (Credential::Bearer(token), _) => Auth::Bearer(token.expose().to_owned()),
            // Not a sign-in: an API key or key pair is never kept under this purpose.
            (Credential::ApiKey(_) | Credential::KeyPair { .. }, _) => {
                return Err(UnusableCredential::NotAPasswordOrToken.into());
            }
        })
    }

    /// The session, fetching it if this engine has none.
    async fn client(&mut self) -> Result<&Client, RuntimeError> {
        if self.client.is_none() {
            let (url, _) = self.session_url()?;
            let url = url.to_owned();
            let client = Client::connect(&self.http, &url, self.auth().await?).await?;
            self.client = Some(client);
        }
        self.client
            .as_ref()
            .ok_or(RuntimeError::Net(NetError::NoSession))
    }

    /// Forget the session after a failure that may mean it is stale: a refused credential, or
    /// a server that answers with a different session state.
    fn forget_if_stale(&mut self, error: &RuntimeError) {
        if error.retry().needs_person() {
            self.client = None;
        }
    }

    /// Check reachability and the credential: fetch the session.
    pub async fn connect(&mut self) -> Result<(), RuntimeError> {
        match self.client().await {
            Ok(_) => Ok(()),
            Err(e) => {
                self.forget_if_stale(&e);
                Err(e)
            }
        }
    }

    /// What the server supports, from the session and the mailbox list.
    fn caps(&self, mailboxes: &Mailboxes, now: Timestamp) -> AccountCaps {
        let roles = mailboxes.roles();
        let push = self
            .client
            .as_ref()
            .is_some_and(|c| c.session.event_source_url.is_some());
        AccountCaps {
            labels: ServerLabels::Supported,
            threads: ServerThreads::Jwz,
            watch: if push {
                WatchMode::Idle
            } else {
                WatchMode::Poll {
                    every: Duration::from_secs(300),
                }
            },
            // Where there is no Archive mailbox, archiving is leaving the inbox: the other
            // mailboxes an email is in are labels, as on a server whose folders are labels.
            archive: match roles.path(MailboxRole::Archive) {
                Some(path) => ArchiveMeans::MoveToFolder(path.to_owned()),
                None => ArchiveMeans::DropInbox,
            },
            folders: roles,
            condstore: Condstore::Absent,
            // Moving is a patch of `mailboxIds`: atomic, and never a copy and a delete.
            move_ext: MoveExt::Supported,
            // Nothing is destroyed but mail the user put in the Trash and emptied; see `outbox`.
            expunge: ExpungeMeans::Forbidden,
            top: Supported::Absent,
            pipelining: Supported::Absent,
            connections: ConnectionBudget { max: 2 },
            observed_at: now,
        }
    }

    /// The stored cursor, if this account has one.
    async fn cursor(&self) -> Result<Option<(String, String)>, RuntimeError> {
        let mailbox = self.mailbox();
        let held = crate::runtime::pass::reading(&self.store, async |read| {
            mail_store::sync::cursor(read, &mailbox).await
        })
        .await?;
        Ok(match held {
            Some(SyncCursor::Jmap {
                email_state,
                mailbox_state,
            }) => Some((email_state, mailbox_state)),
            _ => None,
        })
    }

    /// The store the account's mail is kept in.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// The first half of a pass: the mailbox list, what changed, headers and bodies.
    ///
    /// It stops short of the outbox so that the caller can act on what arrived, with what the
    /// server was seen to support, before the outbox drains: what that queues leaves in the same
    /// pass ([`Midway`]), as an IMAP pass's rules do. [`JmapEngine::outbox`] is the second half.
    ///
    /// Failures after the session is fetched are folded into the report rather than returned,
    /// like an IMAP pass's: a body that will not download is worth seeing and is no reason to
    /// abandon the headers already in hand. A refused credential ends the pass at once and says
    /// so, so a watch stops instead of retrying it every minute.
    pub async fn pass_until_outbox(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<Midway, RuntimeError> {
        let mut report = SyncReport::default();
        if let Err(e) = self.connect().await {
            let retry = e.retry();
            if retry.needs_person() {
                report.saw(&retry);
                report.needs_attention.push(e.to_string());
                return Ok(Midway {
                    report,
                    caps: None,
                    stopped: true,
                });
            }
            return Err(e);
        }
        let mut stopped = false;
        for step in [Step::Mail, Step::Bodies] {
            if cancel.is_cancelled() {
                stopped = true;
                break;
            }
            let done = match step {
                Step::Mail => self.sync(now, HEADERS_PER_PASS, &mut report).await,
                Step::Bodies => self.fetch_bodies(now, BODIES_PER_PASS, &mut report).await,
            };
            if let Err(e) = done {
                self.forget_if_stale(&e);
                let retry = e.retry();
                report.saw(&retry);
                report.needs_attention.push(e.to_string());
                if retry.needs_person() {
                    stopped = true;
                    break;
                }
            }
        }
        let caps = self
            .mailboxes
            .as_ref()
            .map(|mailboxes| self.caps(mailboxes, now));
        Ok(Midway {
            report,
            caps,
            stopped,
        })
    }

    /// The second half of a pass: the outbox drains, with whatever the caller queued since
    /// [`JmapEngine::pass_until_outbox`]. Not at all when that stopped, or `cancel` has fired.
    pub async fn outbox(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
        midway: Midway,
    ) -> SyncReport {
        let Midway {
            mut report,
            stopped,
            ..
        } = midway;
        if stopped || cancel.is_cancelled() {
            return report;
        }
        if let Err(e) = self.drain_into(now, &mut report).await {
            self.forget_if_stale(&e);
            let retry = e.retry();
            report.saw(&retry);
            report.needs_attention.push(e.to_string());
        }
        report
    }

    /// The outbox alone, as `mailo import --to-mailbox` wants it after queueing uploads.
    pub async fn drain_outbox(&mut self, now: Timestamp) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        self.drain_into(now, &mut report).await?;
        Ok(report)
    }
}

/// What a pass has done before its outbox drains: its report so far and what the server was seen to
/// support, for the caller to act on what arrived in between.
#[derive(Debug)]
pub struct Midway {
    pub report: SyncReport,
    /// What the server was seen to support, once its mailboxes are known.
    pub caps: Option<AccountCaps>,
    /// Whether the pass ended early (a credential refused, or the pass cancelled): the outbox
    /// is then left for the next one.
    pub stopped: bool,
}

/// The parts of a pass before its outbox.
#[derive(Debug, Clone, Copy)]
enum Step {
    Mail,
    Bodies,
}

/// The ids among `remotes` that are JMAP emails, each once.
fn email_ids(remotes: &[RemoteRef]) -> Vec<JmapEmailId> {
    let mut ids: Vec<JmapEmailId> = Vec::new();
    for remote in remotes {
        if let RemoteRef::Jmap { email_id } = remote
            && !ids.contains(email_id)
        {
            ids.push(email_id.clone());
        }
    }
    ids
}
