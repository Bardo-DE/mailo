//! What a pass asks of the engine it drives, so that there is one pass whatever the protocol
//! underneath: IMAP and POP3 on a session, Graph over HTTPS.

use crate::engine::AccountEngine;
use crate::runtime::courier::PartBudget;
use crate::runtime::{GraphEngine, Pop3Engine, RuntimeError, SyncReport};
use jiff::Timestamp;
use mail_domain::{AccountCaps, MailboxRef};
use mail_store::Store;
use tokio_util::sync::CancellationToken;

/// An engine for an account of folders.
///
/// A step that keeps mail reports into the caller's [`SyncReport`], so what arrived before it
/// failed is still acted on.
pub(super) trait Driven {
    fn store(&self) -> &Store;

    /// What the server is believed to support.
    fn caps(&self) -> Option<&AccountCaps>;

    /// Whether the server can be reached, asked once before a pass. An engine with no connection
    /// to open is answered by its first request.
    async fn reachable(&mut self) -> Result<(), RuntimeError> {
        Ok(())
    }

    async fn caps_are_stale(&self, now: Timestamp) -> bool;

    async fn refresh_caps(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError>;

    async fn folders_unlisted(&self) -> bool;

    async fn refresh_folders(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError>;

    /// What is new in `mailbox`, as headers.
    async fn headers(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError>;

    /// What changed on mail held here, where that is asked apart from what is new.
    async fn sweep(
        &mut self,
        _mailbox: &MailboxRef,
        _cancel: &CancellationToken,
        _now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        Ok(SyncReport::default())
    }

    async fn bodies(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError>;

    /// The attachments a body fetch left on the server, for one that leaves any.
    async fn parts(
        &mut self,
        _mailbox: &MailboxRef,
        _cancel: &CancellationToken,
        _budget: PartBudget,
    ) -> Result<SyncReport, RuntimeError> {
        Ok(SyncReport::default())
    }

    async fn drain(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError>;

    /// The pass is over: close what it held open.
    async fn let_go(&mut self) {}
}

impl<B: mail_proto::Backend + Send> Driven for AccountEngine<B> {
    fn store(&self) -> &Store {
        self.store()
    }

    fn caps(&self) -> Option<&AccountCaps> {
        Some(self.caps())
    }

    async fn reachable(&mut self) -> Result<(), RuntimeError> {
        self.reachable().await
    }

    async fn caps_are_stale(&self, now: Timestamp) -> bool {
        self.caps_are_stale(now)
    }

    async fn refresh_caps(
        &mut self,
        cancel: &CancellationToken,
        _: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.refresh_caps(cancel).await.map(drop)
    }

    async fn folders_unlisted(&self) -> bool {
        self.folders_unlisted().await
    }

    async fn refresh_folders(
        &mut self,
        cancel: &CancellationToken,
        _: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.refresh_folders(cancel).await.map(drop)
    }

    async fn headers(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        *report = self.sync(mailbox, cancel, now, budget).await?;
        Ok(())
    }

    async fn sweep(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        self.sweep(mailbox, cancel, now).await
    }

    async fn bodies(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        *report = self.fetch_bodies(mailbox, cancel, now, budget).await?;
        Ok(())
    }

    async fn parts(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        budget: PartBudget,
    ) -> Result<SyncReport, RuntimeError> {
        self.fetch_remote_parts(mailbox, cancel, budget).await
    }

    async fn drain(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        self.drain_outbox(cancel, now).await
    }

    async fn let_go(&mut self) {
        self.let_go().await;
    }
}

/// A step that was stopped, because the person closed the app or switched accounts, has not
/// failed: what it kept is kept, and the next pass goes on from there.
fn unless_stopped(step: Result<(), RuntimeError>) -> Result<(), RuntimeError> {
    match step {
        Err(RuntimeError::Cancelled) => Ok(()),
        step => step,
    }
}

/// Graph's pages say what changed and what left along with what is new, and its bodies come
/// whole, so there is nothing to sweep and nothing left behind.
impl Driven for GraphEngine {
    fn store(&self) -> &Store {
        self.store()
    }

    fn caps(&self) -> Option<&AccountCaps> {
        self.caps()
    }

    async fn caps_are_stale(&self, now: Timestamp) -> bool {
        self.caps_are_stale(now).await
    }

    async fn refresh_caps(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.refresh_folders(cancel, now).await
    }

    async fn folders_unlisted(&self) -> bool {
        self.folders_unlisted().await
    }

    async fn refresh_folders(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.refresh_folders(cancel, now).await
    }

    async fn headers(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        unless_stopped(self.sync(mailbox, cancel, now, budget, report).await)
    }

    async fn bodies(
        &mut self,
        mailbox: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        unless_stopped(
            self.fetch_bodies(mailbox, cancel, now, budget, report)
                .await,
        )
    }

    async fn drain(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        self.drain_outbox(cancel, now).await
    }
}

/// A maildrop is one mailbox with no folders and no state. Every look at it lists the whole of it,
/// so what left is found along with what is new.
impl Driven for Pop3Engine {
    fn store(&self) -> &Store {
        self.store()
    }

    fn caps(&self) -> Option<&AccountCaps> {
        self.caps()
    }

    async fn reachable(&mut self) -> Result<(), RuntimeError> {
        Pop3Engine::reachable(self).await
    }

    async fn caps_are_stale(&self, now: Timestamp) -> bool {
        self.caps_are_stale(now)
    }

    async fn refresh_caps(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.refresh_caps(cancel, now).await
    }

    async fn folders_unlisted(&self) -> bool {
        false
    }

    async fn refresh_folders(
        &mut self,
        _: &CancellationToken,
        _: Timestamp,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }

    async fn headers(
        &mut self,
        _: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        unless_stopped(self.sync(cancel, now, budget, report).await)
    }

    async fn bodies(
        &mut self,
        _: &MailboxRef,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        unless_stopped(self.fetch_bodies(cancel, now, budget, report).await)
    }

    async fn drain(
        &mut self,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<SyncReport, RuntimeError> {
        self.drain_outbox(cancel, now).await
    }
}
