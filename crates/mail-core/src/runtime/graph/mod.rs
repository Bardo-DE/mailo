//! Driving a Microsoft Graph account: [`mail_backends::graph::Graph`] and
//! [`crate::runtime::courier`] put together, a folder at a time. How Graph is asked is the
//! backend's, and what is kept is the courier's; what a pass does and in what order is
//! `crate::sync`'s, as for every account of folders.

pub mod push;

use crate::runtime::courier::Courier;
use crate::runtime::sending::Login;
use crate::runtime::server_drafts::Untried;
use crate::runtime::wanted::Wanted;
use crate::runtime::{Logged, RuntimeError, Searched, SyncReport};
use jiff::{SignedDuration, Timestamp};
use mail_auth::tokens::{GraphReach, graph_token};
use mail_auth::{ClientRegistry, Held, TokenSource, UnusableCredential, Vault};
use mail_backends::AutoReply;
use mail_backends::graph::Graph;
use mail_domain::{
    AccountCaps, AccountId, AccountPlan, AuthPlan, Filter, MailboxRef, MessageId, RemoteRef,
    Vacation, WatchMode, presets::graph_poll_every,
};
use mail_store::{Store, StoreError, folder};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Drives one account that reads through Graph.
#[derive(Debug)]
pub struct GraphEngine {
    server: Graph,
    courier: Courier,
}

impl GraphEngine {
    /// An engine for an account last seen to support `caps`, presenting the Graph token `tokens`
    /// gives it.
    pub fn new(
        account: AccountId,
        plan: &AccountPlan,
        caps: AccountCaps,
        store: Arc<Store>,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, RuntimeError> {
        Ok(Self {
            server: Graph::new(account.clone(), caps.clone(), tokens)?,
            courier: Courier {
                mailbox: MailboxRef {
                    account: account.clone(),
                    path: "INBOX".to_owned(),
                },
                account,
                store,
                wanted: Wanted::default(),
                // The token it reads with, but a send Graph refuses is the message's trouble: the
                // next page asked for says whether the account's sign-in is.
                login: Login::Apart,
                caps: Some(caps),
                listed: None,
                sizes: Default::default(),
                since: None,
                synced: Vec::new(),
                plan: plan.clone(),
                untried: Untried::Off,
            },
        })
    }

    /// Ask `me` instead of Graph: a test's own listener.
    pub fn at(mut self, me: impl Into<String>) -> Self {
        self.server = self.server.at(me);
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

    /// What the mailbox was last seen to support, with the folders the person picked over it.
    pub fn caps(&self) -> Option<&AccountCaps> {
        self.courier.caps.as_ref()
    }

    /// How many folders the store holds for this account.
    async fn folders_held(&self) -> Result<usize, StoreError> {
        let mut read = self.courier.store.read().await?;
        Ok(folder::list(&mut read, &self.courier.account).await?.len())
    }

    /// Whether no folders have been listed yet, as for an account just added.
    pub async fn folders_unlisted(&self) -> bool {
        self.folders_held()
            .await
            // folders that cannot be counted are not taken for none: a pass reads them again
            .is_ok_and(|held| held == 0)
    }

    /// Whether what is known of the mailbox is a day old, or polls it slower than its folders now
    /// allow: an interval stored before it was shortened would otherwise stay for up to a day.
    pub async fn caps_are_stale(&self, now: Timestamp) -> bool {
        let Some(caps) = self.caps() else {
            return true;
        };
        if now.duration_since(caps.observed_at) > SignedDuration::from_hours(24) {
            return true;
        }
        let WatchMode::Poll { every } = caps.watch else {
            return true;
        };
        self.folders_held()
            .await
            .or_log("the folders could not be counted")
            .is_some_and(|held| every > graph_poll_every(held))
    }

    /// List the folders, and keep them with what the mailbox supports.
    pub async fn refresh_folders(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.courier.folders(&self.server, cancel, now).await
    }

    /// Follow what changed in `mailbox`, at most `budget` messages of it.
    pub async fn sync(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        self.courier.mailbox = mailbox.clone();
        self.courier
            .follow(&self.server, cancel, now, budget, report)
            .await
    }

    /// Fetch at most `budget` of the bodies `mailbox` holds headers for.
    pub async fn fetch_bodies(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        self.courier.mailbox = mailbox.clone();
        self.courier
            .bodies(&self.server, cancel, now, budget, report)
            .await
    }

    /// Fetch one message's body now, and store it: what the reader asks for when it opens a
    /// message a pass has not yet reached.
    pub async fn fetch_body(
        &self,
        message: MessageId,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let mine = |remote: &RemoteRef| matches!(remote, RemoteRef::Graph { .. });
        self.courier
            .body_of(&self.server, message, mine, cancel, now)
            .await
    }

    /// Sync this mailbox's drafts. It is built against a fake and waits for a look at a real
    /// account ([`Untried`]).
    pub fn with_graph_drafts_awaiting_a_real_account(mut self) -> Self {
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

    /// Send what is due in the outbox.
    pub async fn drain_outbox(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        self.courier
            .drain(
                &self.server,
                &self.server,
                &self.server,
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

    /// Search the mailbox for `filter`, and keep the headers of what it finds here.
    pub async fn search_graph(
        &self,
        filter: &Filter,
        now: Timestamp,
    ) -> Result<Searched, RuntimeError> {
        self.courier
            .search(&self.server, &self.server, filter, &[], now)
            .await
    }
}

/// Make the mailbox's automatic replies the reply `vacation` is, or switch them off for `None`,
/// signed in as the account's mail is: its Graph token fetched or refreshed through `secrets`,
/// with the OAuth client `saved` holds for its issuer.
pub async fn set_replies(
    account: AccountId,
    plan: &AccountPlan,
    caps: AccountCaps,
    vacation: Option<&Vacation>,
    saved: &ClientRegistry,
    secrets: &Vault,
    now: Timestamp,
) -> Result<(), RuntimeError> {
    let AuthPlan::OAuth { issuer, .. } = &plan.auth else {
        return Err(UnusableCredential::GraphNeedsMicrosoft.into());
    };
    let client =
        mail_auth::clients::client(saved, issuer).ok_or(UnusableCredential::NoOAuthClient)?;
    let reach = GraphReach::of(plan);
    let token = graph_token(account.clone(), client, reach, secrets, now).await?;
    let server = Graph::new(account, caps, Arc::new(Held::new(token)))?;
    Ok(server.reply(vacation, now).await?)
}
