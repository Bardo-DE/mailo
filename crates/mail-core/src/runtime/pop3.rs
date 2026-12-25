//! Driving a POP3 account: its maildrop and [`crate::runtime::courier`] put together.

use crate::runtime::courier::Courier;
use crate::runtime::sending::{self, Login};
use crate::runtime::wanted::Wanted;
use crate::runtime::{RuntimeError, SyncReport};
use jiff::{SignedDuration, Timestamp};
use mail_auth::TokenSource;
use mail_backends::socket::{Pop3, ServerCopies};
use mail_backends::{Action, Got, Remote};
use mail_domain::{AccountCaps, AccountId, AccountPlan, MailboxRef, RemoteRef};
use mail_net::time::Clock;
use mail_store::{Store, remote};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Drives one POP3 account: one mailbox, `INBOX`.
pub struct Pop3Engine {
    server: Pop3,
    courier: Courier,
    tokens: Arc<dyn TokenSource>,
    clock: Clock,
    /// The `/me` an account that sends through Graph is sent from. Graph's own, except under test.
    graph_me: String,
}

impl std::fmt::Debug for Pop3Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pop3Engine")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl Pop3Engine {
    /// An engine for an account last seen to support `caps`, whose copies on the server are
    /// `copies`, receiving and sending with what `tokens` gives.
    pub fn new(
        account: AccountId,
        plan: AccountPlan,
        caps: AccountCaps,
        copies: ServerCopies,
        store: Arc<Store>,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, RuntimeError> {
        let clock = Clock::system();
        Ok(Self {
            server: Pop3::new(&plan, caps.clone(), copies, tokens.clone(), clock.clone())?,
            courier: Courier {
                mailbox: MailboxRef {
                    account: account.clone(),
                    path: "INBOX".to_owned(),
                },
                account,
                store,
                wanted: Wanted::default(),
                login: Login::Apart,
                caps: Some(caps),
                listed: None,
                sizes: Default::default(),
                since: None,
                synced: Vec::new(),
                plan,
                untried: crate::runtime::server_drafts::Untried::Off,
            },
            tokens,
            clock,
            graph_me: mail_domain::providers::graph().me.as_str().to_owned(),
        })
    }

    /// Send through `me` instead of Graph, where the account sends through it: a test's listener.
    pub fn with_graph_at(mut self, me: impl Into<String>) -> Self {
        self.graph_me = me.into();
        self
    }

    /// Fetch bodies in the order `wanted` says, and leave out what it says the window is
    /// fetching itself. An engine without it fetches in the ordinary order.
    pub fn with_wanted(mut self, wanted: Wanted) -> Self {
        self.courier.wanted = wanted;
        self
    }

    /// Fetch by itself only the bodies of messages dated at `since` or later; `None` for all.
    pub fn downloading_since(mut self, since: Option<Timestamp>) -> Self {
        self.courier.since = since;
        self
    }

    /// The store the account's mail is kept in.
    pub fn store(&self) -> &Arc<Store> {
        &self.courier.store
    }

    /// What the server was last seen to support.
    pub fn caps(&self) -> Option<&AccountCaps> {
        self.courier.caps.as_ref()
    }

    /// Whether what is known of the server is a day old: it gains and loses extensions as it is
    /// upgraded.
    pub fn caps_are_stale(&self, now: Timestamp) -> bool {
        self.caps().is_none_or(|caps| {
            now.duration_since(caps.observed_at) > SignedDuration::from_hours(24)
        })
    }

    /// Whether the server can be reached.
    pub async fn reachable(&self) -> Result<(), RuntimeError> {
        Ok(self.server.reach().await?)
    }

    /// Sign in, and keep what the server supports.
    pub async fn refresh_caps(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.courier.folders(&self.server, cancel, now).await
    }

    /// Keep the headers of what is new, at most `budget` of them, and let go of what has left the
    /// server.
    pub async fn sync(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        self.courier
            .sync(&self.server, cancel, now, budget, report)
            .await
    }

    /// Fetch at most `budget` of the bodies held as headers alone.
    pub async fn fetch_bodies(
        &self,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        self.courier
            .bodies(&self.server, cancel, now, budget, report)
            .await
    }

    /// Send what is due in the outbox.
    pub async fn drain_outbox(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        let outgoing = sending::through(
            &self.courier.plan,
            self.tokens.clone(),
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
        Ok(report)
    }

    /// Remove the server's copies of `remotes`, for an account whose copies are
    /// [`ServerCopies::Removable`]. How many went.
    ///
    /// Only what the server was last seen to hold. Each is let go of here first
    /// ([`remote::let_go_of`]), so the message stays held here alone, and the next sync, which will
    /// not list it, does not read it as deleted elsewhere. Should the server refuse, that sync
    /// lists it again and finds the message it is by its identity.
    pub async fn remove_copies(
        &self,
        remotes: Vec<RemoteRef>,
        cancel: &CancellationToken,
    ) -> Result<usize, RuntimeError> {
        let going = self.server.holds(remotes);
        if going.is_empty() {
            return Ok(0);
        }
        let mut write = self.courier.store.write().await?;
        remote::let_go_of(&mut write, &self.courier.account, &going).await?;
        write.commit().await?;
        let count = going.len();
        let Got { end, .. } = self
            .server
            .carry_out(Action::Destroy { remotes: going }, cancel)
            .await;
        end?;
        Ok(count)
    }
}
