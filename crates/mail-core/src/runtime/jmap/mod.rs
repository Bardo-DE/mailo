//! Driving a JMAP account: [`mail_backends::jmap::Jmap`] and [`crate::runtime::courier`] put
//! together. What a pass does and in what order is here; how the server is asked is the
//! backend's, and what is kept is the courier's.

use crate::runtime::courier::Courier;
use crate::runtime::pass::due_alarm;
use crate::runtime::sending::Login;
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

/// Most headers one pass fetches; the rest wait for the next, like an IMAP folder's.
pub const HEADERS_PER_PASS: usize = 200;
/// Most bodies one pass fetches.
pub const BODIES_PER_PASS: usize = 100;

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

    /// The one mailbox every address of this account is held under.
    pub fn mailbox(&self) -> MailboxRef {
        self.courier.mailbox.clone()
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

    async fn drain_into(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        self.courier
            .drain(
                &self.server,
                &self.server,
                &self.server,
                cancel,
                now,
                report,
            )
            .await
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
                Step::Mail => match self.courier.folders(&self.server, cancel, now).await {
                    Ok(()) => {
                        self.courier
                            .sync(&self.server, cancel, now, HEADERS_PER_PASS, &mut report)
                            .await
                    }
                    Err(e) => Err(e),
                },
                Step::Bodies => {
                    self.courier
                        .bodies(&self.server, cancel, now, BODIES_PER_PASS, &mut report)
                        .await
                }
            };
            // Closed or switched away from: not a failure to tell anyone of.
            if matches!(done, Err(RuntimeError::Cancelled)) {
                stopped = true;
                break;
            }
            if let Err(e) = done {
                let retry = e.retry();
                report.saw(&retry);
                report.needs_attention.push(e.to_string());
                if retry.needs_person() {
                    stopped = true;
                    break;
                }
            }
        }
        let caps = self.courier.caps.clone();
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
        if let Err(e) = self.drain_into(cancel, now, &mut report).await {
            let retry = e.retry();
            report.saw(&retry);
            report.needs_attention.push(e.to_string());
        }
        report
    }

    /// The outbox alone, as `mailo import --to-mailbox` wants it after queueing uploads.
    pub async fn drain_outbox(&mut self, now: Timestamp) -> Result<SyncReport, RuntimeError> {
        let mut report = SyncReport::default();
        self.drain_into(&CancellationToken::new(), now, &mut report)
            .await?;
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
