//! Driving a JMAP account: [`mail_backends::jmap::Jmap`] and [`crate::runtime::courier`] put
//! together. What a pass does and in what order is here; how the server is asked is the
//! backend's, and what is kept is the courier's.

use crate::runtime::courier::Courier;
use crate::runtime::pass::due_alarm;
use crate::runtime::sending::Login;
use crate::runtime::server_drafts::Untried;
use crate::runtime::{RuntimeError, Searched, SyncReport, Woke};
use jiff::Timestamp;
use mail_auth::TokenSource;
use mail_backends::jmap::Jmap;
use mail_backends::{AutoReply, Heard, Push, Quota};
use mail_domain::{
    AccountCaps, AccountId, AccountPlan, Filter, JMAP_ALL, LabelId, MailboxRef, MessageId,
    RemoteRef, Retryable, Vacation,
};
use mail_net::time::Clock;
use mail_proto::Storage;
use mail_store::Store;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Drives one JMAP account.
pub struct JmapEngine {
    server: Jmap,
    courier: Courier,
    pushes: bool,
    /// How often a waiting watch looks in the outbox for a send that has come due.
    outbox_every: Duration,
    /// What time it is and how a wait is timed: the program's, or a test's paused one.
    clock: Clock,
}

impl std::fmt::Debug for JmapEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JmapEngine")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl JmapEngine {
    /// An engine that presents the credential `tokens` gives it.
    pub fn new(
        account: AccountId,
        plan: AccountPlan,
        store: Arc<Store>,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, RuntimeError> {
        let clock = Clock::system();
        Ok(Self {
            server: Jmap::new(account.clone(), &plan, tokens, clock.clone())?,
            courier: Courier {
                mailbox: MailboxRef {
                    account: account.clone(),
                    path: JMAP_ALL.to_owned(),
                },
                account,
                store,
                wanted: crate::runtime::wanted::Wanted::default(),
                login: Login::Shared,
                caps: None,
                listed: None,
                sizes: Default::default(),
                since: None,
                synced: Vec::new(),
                plan,
                untried: Untried::Off,
            },
            pushes: false,
            outbox_every: Duration::from_secs(15),
            clock,
        })
    }

    /// Tell the time and time every wait by `clock`.
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.server = self.server.with_clock(clock.clone());
        self.clock = clock;
        self
    }

    /// Fetch bodies in the order `wanted` says, and leave out what it says the window is
    /// fetching itself. An engine without it fetches in the ordinary order.
    pub fn with_wanted(mut self, wanted: crate::runtime::wanted::Wanted) -> Self {
        self.courier.wanted = wanted;
        self
    }

    /// Fetch by itself only the bodies of messages dated at `since` or later; `None` for all.
    pub fn downloading_since(mut self, since: Option<Timestamp>) -> Self {
        self.courier.since = since;
        self
    }

    /// Fetch one message's body now, and store it: what the reader asks for when it opens a
    /// message no pass has fetched whole.
    pub async fn fetch_body(
        &self,
        message: MessageId,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let mine = |remote: &RemoteRef| matches!(remote, RemoteRef::Jmap { .. });
        self.courier
            .body_of(&self.server, message, mine, cancel, now)
            .await
    }

    /// The store the account's mail is kept in.
    pub fn store(&self) -> &Arc<Store> {
        &self.courier.store
    }

    /// Check reachability and the credential: fetch the session.
    pub async fn connect(&mut self) -> Result<(), RuntimeError> {
        let session = self.server.session().await?;
        self.pushes = session.session.event_source_url.is_some();
        Ok(())
    }

    /// Whether the session names an event source, so [`Self::wait`] is woken by the server.
    pub fn pushes(&self) -> bool {
        self.pushes
    }

    /// Search the server for `filter`, and keep what it finds here.
    ///
    /// `labels` is every label this client knows on the account, by name: on JMAP a label is a
    /// mailbox. [`Searched::Unsaid`], with nothing sent, when the query cannot be asked
    /// faithfully.
    pub async fn search_jmap(
        &mut self,
        filter: &Filter,
        labels: &[(LabelId, String)],
        now: Timestamp,
    ) -> Result<Searched, RuntimeError> {
        self.courier
            .folders(&self.server, &CancellationToken::new(), now)
            .await?;
        self.courier
            .search(&self.server, &self.server, filter, labels, now)
            .await
    }

    /// The account's mail storage as the server counts it: `None` when the server keeps no
    /// quota for it.
    pub async fn quota_jmap(&mut self) -> Result<Option<Storage>, RuntimeError> {
        Ok(self.server.quota().await?)
    }

    /// Make the account's reply on the server `vacation`, or switch it off for `None`.
    pub async fn set_vacation(&mut self, vacation: Option<&Vacation>) -> Result<(), RuntimeError> {
        Ok(self.server.reply(vacation, self.clock.now()).await?)
    }

    /// Wait for news from the server, a send coming due, or `poll`, whichever is first.
    ///
    /// Push where the session names an event source; a plain sleep otherwise, and after a
    /// stream that ended without news. Reads the wall clock, as a watch must.
    pub async fn wait(
        &mut self,
        cancel: &CancellationToken,
        poll: Duration,
    ) -> Result<Woke, RuntimeError> {
        let alarm = due_alarm(
            self.clock.clone(),
            self.courier.store.clone(),
            self.courier.account.clone(),
            self.clock.now(),
            self.outbox_every,
        );
        tokio::pin!(alarm);
        if self.pushes {
            let since = self.courier.cursor().await?;
            tokio::select! {
                heard = self.server.hear(since.as_ref()) => match heard? {
                    Heard::News => return Ok(Woke::Mail),
                    // The stream ended without news: the interval below is the floor.
                    Heard::Nothing => {}
                },
                () = &mut alarm => return Ok(Woke::Due),
                () = cancel.cancelled() => return Err(RuntimeError::Cancelled),
            }
        }
        tokio::select! {
            () = self.clock.sleep(poll) => Ok(Woke::Interval),
            () = &mut alarm => Ok(Woke::Due),
            () = cancel.cancelled() => Err(RuntimeError::Cancelled),
        }
    }

    /// What the server was seen to support, once its mailboxes are known.
    pub fn caps(&self) -> Option<&AccountCaps> {
        self.courier.caps.as_ref()
    }

    /// The mailbox list, what changed since the last pass, and the headers of what is new, at most
    /// `budget` of them.
    pub async fn sync(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        self.courier.folders(&self.server, cancel, now).await?;
        self.courier
            .sync(&self.server, cancel, now, budget, report)
            .await
    }

    /// Download the bodies still wanted, at most `budget`.
    pub async fn fetch_bodies(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        self.courier
            .bodies(&self.server, cancel, now, budget, report)
            .await
    }

    /// Bring this account's drafts and the copies of them on its server into step
    /// ([`crate::runtime::drafts`]).
    pub async fn sync_drafts(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.courier.sync_drafts(&self.server, cancel, now).await
    }

    /// Send what the outbox holds, and nothing once `cancel` has fired. What stops it part way is
    /// in the report beside what had gone, not an error.
    pub async fn drain_outbox(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        if cancel.is_cancelled() {
            return Ok(report);
        }
        let drained = self
            .courier
            .drain(
                &self.server,
                &self.server,
                &self.server,
                cancel,
                now,
                &mut report,
            )
            .await;
        let removed = match drained {
            Ok(()) => {
                self.courier
                    .remove_dropped_drafts(&self.server, cancel, now, &mut report)
                    .await
            }
            failed => failed,
        };
        if let Err(e) = removed {
            report.saw(&e.retry());
            report.needs_attention.push(e.to_string());
        }
        Ok(report)
    }
}
