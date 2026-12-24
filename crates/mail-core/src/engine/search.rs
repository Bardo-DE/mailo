//! Searching an IMAP account's server from its engine.
//!
//! It ends as every search does: the addresses the server named, newest first and at most
//! [`SERVER_HITS`]; those not held here fetched as headers and absorbed by
//! [`AccountEngine::absorb_headers`], the path a sync keeps headers by; the new ones marked as
//! found on the server.

use super::AccountEngine;
use crate::runtime::error::refused_fresh;
use crate::runtime::pass::first_stored;
use crate::runtime::search::{SERVER_HITS, Searched, ServerHits};
use crate::runtime::{RuntimeError, drive};
use crate::secrets::tokens::{AfterRefusal, Token};
use jiff::Timestamp;
use mail_domain::{Filter, LabelId, MailboxRef, ProtoOp, RemoteRef, Retry, Retryable};
use mail_proto::backend::{Found, ImapBackend};
use mail_proto::search::imap::{ImapCtx, ImapPlan};
use mail_proto::search::{Asked, imap};
use mail_proto::{Backend, ProtoOutcome};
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
            account: self.account.clone(),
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
        let found = self.imap_search(plan, cancel).await?;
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
                account: self.account.clone(),
                path: mailbox,
            };
            let wanted = self.not_held(&remotes).await?;
            if !wanted.is_empty() {
                let outcome = self
                    .run(ProtoOp::FetchHeaders { remotes: wanted }, cancel)
                    .await?;
                if let ProtoOutcome::Fetched {
                    items,
                    flags,
                    flag_colors,
                    label_names,
                } = outcome
                {
                    let said = super::Said {
                        flags,
                        flag_colors,
                        label_names,
                    };
                    self.keep_found(&mailbox, items, said, now, &mut hits)
                        .await?;
                }
            }
            hits.hold(self.held(&remotes).await?);
        }
        Ok(Searched::Found(hits))
    }

    /// Run the search walk on a connection of its own, with a fresh token, and once more with a
    /// new one if the server refuses it — as every operation is run ([`Self::run`]).
    async fn imap_search(
        &mut self,
        plan: ImapPlan,
        cancel: &CancellationToken,
    ) -> Result<Vec<Found>, RuntimeError> {
        if let Some(tokens) = &self.tokens {
            tokens.ahead(Token::Incoming).await?;
        }
        let first = self.imap_search_once(plan.clone(), cancel).await;
        let refused = matches!(&first, Err(e) if matches!(e.retry(), Retry::NeedsReauth));
        let Some(tokens) = self.tokens.as_ref().filter(|_| refused) else {
            return first;
        };
        match tokens.after_refusal(Token::Incoming).await? {
            AfterRefusal::TryAgain => self
                .imap_search_once(plan, cancel)
                .await
                .map_err(refused_fresh),
            AfterRefusal::StillRefused => first.map_err(refused_fresh),
            AfterRefusal::NotRenewable => first,
        }
    }

    async fn imap_search_once(
        &mut self,
        plan: ImapPlan,
        cancel: &CancellationToken,
    ) -> Result<Vec<Found>, RuntimeError> {
        let mut transport = self.connect().await?;
        let mut walk = self.backend.searching(plan);
        Ok(drive(&mut walk, &mut transport, cancel).await?)
    }
}

impl<B: Backend> AccountEngine<B> {
    /// Of `remotes`, those that name nothing held here.
    async fn not_held(&self, remotes: &[RemoteRef]) -> Result<Vec<RemoteRef>, RuntimeError> {
        let mut read = self.store.read().await?;
        let held = remote::held_at(&mut read, &self.account, remotes).await?;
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
        let mut read = self.store.read().await?;
        Ok(remote::held_at(&mut read, &self.account, remotes)
            .await?
            .into_iter()
            .map(|(_, id)| id)
            .collect())
    }

    /// Keep headers a search fetched, and mark what is new to this computer as found there.
    async fn keep_found(
        &self,
        mailbox: &MailboxRef,
        items: Vec<(RemoteRef, Vec<u8>)>,
        said: super::Said,
        now: Timestamp,
        hits: &mut ServerHits,
    ) -> Result<(), RuntimeError> {
        // What a search could not read is logged where it was skipped; a search has no pass to
        // report it to.
        let stored = self.absorb_headers(mailbox, items, said, now).await?;
        let new: Vec<_> = first_stored(&stored.patch).collect();
        let mut write = self.store.write().await?;
        message::mark_found(&mut write, &self.account, &new, now).await?;
        write.commit().await?;
        hits.fetched += new.len();
        Ok(())
    }
}
