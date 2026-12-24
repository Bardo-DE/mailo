//! Searching an IMAP account's server from its engine.
//!
//! It ends as every search does: the addresses the server named, newest first and at most
//! [`SERVER_HITS`]; those not held here fetched as headers and absorbed by
//! [`Courier::headers`](crate::runtime::courier::Courier), the path a sync keeps headers by; the new ones marked as
//! found on the server.

use super::AccountEngine;
use crate::backend::Depth;
use crate::runtime::search::{SERVER_HITS, Searched, ServerHits};
use crate::runtime::{RuntimeError, SyncReport, drive};
use jiff::Timestamp;
use mail_domain::{Filter, LabelId, MailboxRef, RemoteRef};
use mail_proto::Backend;
use mail_proto::backend::{Found, ImapBackend};
use mail_proto::search::imap::ImapCtx;
use mail_proto::search::{Asked, imap};
use mail_store::{message, remote};
use tokio_util::sync::CancellationToken;

impl AccountEngine<ImapBackend> {
    /// Search the IMAP server for `filter`, and keep what it finds here.
    ///
    /// `labels` is every label this client knows on the account, by name, for `label:` on
    /// Gmail. [`Searched::Unsaid`], with nothing sent, when the query cannot be asked faithfully.
    pub async fn search_imap(
        &mut self,
        filter: &Filter,
        labels: &[(LabelId, String)],
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<Searched, RuntimeError> {
        let folders: Vec<mail_domain::Folder> = self
            .folders_listed()
            .await?
            .into_iter()
            .map(|stored| stored.folder)
            .collect();
        let caps = self.caps().clone();
        let ctx = ImapCtx {
            account: self.courier.account.clone(),
            folders: &folders,
            roles: &caps.folders,
            labels: caps.labels,
            labels_named: labels,
        };
        let plan = match imap::translate(&filter.at(now), &ctx) {
            Err(unsaid) => return Ok(Searched::Unsaid(unsaid)),
            Ok(Asked::Nothing) => return Ok(Searched::Found(ServerHits::default())),
            Ok(Asked::Ask(plan)) => plan,
        };
        let found = self.server.walk(|backend, line| {
            let (plan, cancel) = (plan.clone(), cancel.clone());
            Box::pin(async move { drive(&mut backend.searching(plan), line, &cancel).await })
        });
        let found = found.await?;
        let mut hits = ServerHits::default();
        let mut room = SERVER_HITS;
        for Found {
            mailbox,
            uidvalidity,
            uids,
            count,
        } in found
        {
            // UIDs count up as mail arrives: the highest are the newest.
            let remotes: Vec<RemoteRef> = uids
                .iter()
                .rev()
                .take(room)
                .map(|&uid| RemoteRef::Imap {
                    mailbox: mailbox.clone(),
                    uidvalidity,
                    uid,
                })
                .collect();
            room -= remotes.len();
            hits.more += count.saturating_sub(remotes.len() as u64);
            let mailbox = MailboxRef {
                account: self.courier.account.clone(),
                path: mailbox,
            };
            let wanted = self.not_held(&remotes).await?;
            if !wanted.is_empty() {
                self.keep_found(&mailbox, &wanted, cancel, now, &mut hits)
                    .await?;
            }
            hits.hold(self.held(&remotes).await?);
        }
        Ok(Searched::Found(hits))
    }
}

impl<B: Backend + Send> AccountEngine<B> {
    /// Of `remotes`, those that name nothing held here.
    async fn not_held(&self, remotes: &[RemoteRef]) -> Result<Vec<RemoteRef>, RuntimeError> {
        let mut read = self.courier.store.read().await?;
        let held = remote::held_at(&mut read, &self.courier.account, remotes).await?;
        drop(read);
        Ok(remotes
            .iter()
            .filter(|r| !held.iter().any(|(h, _)| h == *r))
            .cloned()
            .collect())
    }

    /// The messages held at `remotes`, in their order.
    async fn held(
        &self,
        remotes: &[RemoteRef],
    ) -> Result<Vec<mail_domain::MessageId>, RuntimeError> {
        let mut read = self.courier.store.read().await?;
        Ok(remote::held_at(&mut read, &self.courier.account, remotes)
            .await?
            .into_iter()
            .map(|(_, id)| id)
            .collect())
    }

    /// Fetch and keep the headers at `wanted`, and mark what is new to this computer as found
    /// there.
    async fn keep_found(
        &mut self,
        mailbox: &MailboxRef,
        wanted: &[RemoteRef],
        cancel: &CancellationToken,
        now: Timestamp,
        hits: &mut ServerHits,
    ) -> Result<(), RuntimeError> {
        self.courier.mailbox = mailbox.clone();
        // What could not be read is logged where it was skipped; a search has no pass to report
        // it to.
        let mut report = SyncReport::default();
        let depth = Depth::Headers { or_whole: false };
        self.courier
            .headers(&self.server, cancel, wanted, depth, now, &mut report)
            .await?;
        let mut write = self.courier.store.write().await?;
        message::mark_found(&mut write, &self.courier.account, &report.arrived, now).await?;
        write.commit().await?;
        hits.fetched += report.arrived.len();
        Ok(())
    }
}
