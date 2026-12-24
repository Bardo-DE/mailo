//! Carrying between a server and the store: what is wanted, what is saved and in what order.
//!
//! It knows [`crate::backend`]'s traits and no protocol. A page is saved before the next is asked
//! for, and the cursor last; an action's reply is settled by what the server did, whole or not.

use crate::backend::{
    self, Action, Bytes, Depth, Did, Got, Hits, Letter, Next, Pull, Remote, Search, Seen, Start,
    Submit,
};
use crate::net::NetError;
use crate::runtime::assemble::{Arrival, Destination, absorb_counted};
use crate::runtime::pass::{dispatched, first_stored, given_up, settle};
use crate::runtime::search::{SERVER_HITS, Searched, ServerHits};
use crate::runtime::sending::{self, Login, Outcome, Then};
use crate::runtime::wanted::Wanted;
use crate::runtime::{Logged, RuntimeError, SyncReport};
use jiff::Timestamp;
use mail_domain::{
    AccountCaps, AccountId, Filter, Ingest, LabelId, MailboxRef, MailboxRole, MessageId, OutboxId,
    ProtoOp, RemoteRef, Retry, Retryable, SendState, SyncCursor, SystemFlag, UidValidity,
};
use mail_logic::dispatch::Dispatch;
use mail_store::outbox::Settle;
use mail_store::{Store, account, folder, message, outbox, remote};
use std::collections::HashSet;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Most pages of changes followed in one pass. Each page's cursor is good to keep, so a pass that
/// stops here resumes from where it got to.
const PAGES: usize = 64;
/// Whole messages asked for at a time, so few are held in memory before they are saved.
const WHOLE_AT_ONCE: usize = 16;

/// One account's mailbox, kept in step with its server.
pub(crate) struct Courier {
    pub account: AccountId,
    pub mailbox: MailboxRef,
    pub store: Arc<Store>,
    pub wanted: Wanted,
    pub login: Login,
    /// What the server was last seen to support.
    pub caps: Option<AccountCaps>,
    /// Which listing of the folders is stored.
    pub listed: Option<String>,
}

/// What the changes since the last pass came to.
struct Changed {
    /// Where they end, unless the server could not say.
    cursor: Option<SyncCursor>,
    named: Vec<RemoteRef>,
    /// How many messages the server holds, where it says.
    holds: Option<u64>,
    /// The server no longer knew the cursor, so what is held here may be out of date.
    expired: bool,
}

impl std::fmt::Debug for Courier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Courier")
            .field("mailbox", &self.mailbox)
            .finish_non_exhaustive()
    }
}

impl Courier {
    /// Store the folders if they changed.
    pub async fn folders(&mut self, pull: &dyn Pull, now: Timestamp) -> Result<(), RuntimeError> {
        let Some(listing) = pull.folders(self.listed.as_deref(), now).await? else {
            return Ok(());
        };
        let mut write = self.store.write().await?;
        // The listing as the server gave it, with the folder work still queued laid over it.
        let work = outbox::folder_work(&mut write, &self.account).await?;
        let folders: Vec<folder::Listed> =
            mail_domain::folder::layered(self.account.clone(), listing.folders, &work)
                .into_iter()
                .map(|folder| folder::Listed {
                    role: listing.caps.folders.role(&folder.path),
                    folder,
                })
                .collect();
        folder::replace_listing(&mut write, &self.account, &folders).await?;
        account::put_caps(&mut write, &self.account, &listing.caps).await?;
        account::put_send_limit(&mut write, &self.account, listing.send_limit).await?;
        write.commit().await?;
        self.caps = Some(listing.caps);
        self.listed = listing.version;
        Ok(())
    }

    /// The stored cursor, if the mailbox has one.
    pub async fn cursor(&self) -> Result<Option<SyncCursor>, RuntimeError> {
        let mut read = self.store.read().await?;
        Ok(mail_store::sync::cursor(&mut read, &self.mailbox).await?)
    }

    /// What changed, what is missing, and the headers of what is new, at most `budget` of them.
    pub async fn sync(
        &mut self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        self.folders(pull, now).await?;
        let changed = match self.cursor().await? {
            Some(cursor) => self.changes(pull, cancel, cursor, now).await?,
            None => Changed {
                cursor: None,
                named: Vec::new(),
                holds: None,
                expired: false,
            },
        };
        let mut read = self.store.read().await?;
        let held = remote::held_in(&mut read, &self.mailbox).await?;
        drop(read);
        let held: HashSet<RemoteRef> = held.into_iter().collect();
        let new: HashSet<&RemoteRef> = changed.named.iter().filter(|r| !held.contains(r)).collect();
        // Caught up only if the server holds exactly what is held here plus what the changes just
        // named. Anything else, a backfill cut short by the budget or a message that would not
        // parse, is settled by a listing.
        let caught_up = changed.cursor.is_some()
            && changed
                .holds
                .is_none_or(|holds| holds == (held.len() + new.len()) as u64);
        let mut wanted = changed.named.clone();
        let mut cursor = changed.cursor;
        if !caught_up {
            let (listed, listed_at) = self.listing(pull, cancel).await?;
            let on_server: HashSet<&RemoteRef> = listed.iter().collect();
            let (still, gone): (Vec<RemoteRef>, Vec<RemoteRef>) =
                held.iter().cloned().partition(|r| on_server.contains(r));
            self.write(Vec::new(), gone, now).await?;
            if changed.expired {
                let Got { got, end } = pull.fetch(&still, Depth::State, cancel).await;
                let seen = got.into_iter().filter_map(|m| m.seen).collect();
                self.write(seen, Vec::new(), now).await?;
                end?;
            }
            wanted.extend(listed);
            // The changes' own cursor where there is one: it is the earlier, and what changed
            // on a message held here after it is not in the listing.
            cursor = cursor.or(Some(listed_at));
        }
        let mut once = HashSet::new();
        wanted.retain(|r| !held.contains(r) && once.insert(r.clone()));
        wanted.truncate(budget);
        self.headers(
            pull,
            cancel,
            &wanted,
            Depth::Headers { or_whole: true },
            now,
            report,
        )
        .await?;
        if let Some(cursor) = cursor {
            self.ingest(
                Ingest {
                    cursor: Some(cursor),
                    ..self.nothing()
                },
                now,
            )
            .await?;
        }
        Ok(())
    }

    /// Save what changed since `cursor`, page by page.
    async fn changes(
        &self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
        mut cursor: SyncCursor,
        now: Timestamp,
    ) -> Result<Changed, RuntimeError> {
        let mut named = Vec::new();
        for _ in 0..PAGES {
            let page = pull
                .page(&self.mailbox.path, Start::Since(&cursor), cancel)
                .await?;
            self.write(page.seen, page.gone, now).await?;
            named.extend(page.named);
            let (reached, holds) = match page.next {
                Next::Since(next) => {
                    cursor = next;
                    continue;
                }
                Next::End { cursor, holds } => (Some(cursor), holds),
                Next::Expired | Next::Onward(_) => (None, None),
            };
            return Ok(Changed {
                expired: reached.is_none(),
                cursor: reached,
                named,
                holds,
            });
        }
        Ok(Changed {
            cursor: Some(cursor),
            named,
            holds: None,
            expired: false,
        })
    }

    /// Every address the server holds, and the cursor to follow changes from after it.
    async fn listing(
        &self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
    ) -> Result<(Vec<RemoteRef>, SyncCursor), RuntimeError> {
        let mut listed = Vec::new();
        let mut walk: Option<String> = None;
        loop {
            let start = walk.as_deref().map_or(Start::Beginning, Start::Onward);
            let page = pull.page(&self.mailbox.path, start, cancel).await?;
            listed.extend(page.named);
            match page.next {
                Next::Onward(next) => walk = Some(next),
                Next::End { cursor, .. } => return Ok((listed, cursor)),
                Next::Since(_) | Next::Expired => {
                    return Err(
                        NetError::Unsupported("a listing that does not end".to_owned()).into(),
                    );
                }
            }
        }
    }

    /// Fetch and store the headers of `wanted`, with their flags, labels and filing.
    async fn headers(
        &self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
        wanted: &[RemoteRef],
        depth: Depth,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        if wanted.is_empty() {
            return Ok(());
        }
        let Got { got, end } = pull.fetch(wanted, depth, cancel).await;
        self.absorb(got, now, report).await?;
        Ok(end?)
    }

    /// Store messages new here, then their flags and labels: those sit on messages that exist.
    async fn absorb(
        &self,
        came: Vec<backend::Message>,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let mut batches: Vec<(MailboxRole, bool, Vec<Arrival>)> = Vec::new();
        let mut seen = Vec::new();
        for message in came {
            // With nothing said of where it is filed, the one role that moves nothing.
            let role = message
                .seen
                .as_ref()
                .map_or(MailboxRole::Archive, |s| s.role);
            seen.extend(message.seen);
            let (raw, headers_only) = match message.bytes {
                Bytes::None => continue,
                Bytes::Headers(raw) => (raw, true),
                Bytes::Whole(raw) => (raw, false),
            };
            let arrival = Arrival {
                remote: message.remote,
                raw,
            };
            match batches
                .iter_mut()
                .find(|(r, h, _)| *r == role && *h == headers_only)
            {
                Some((_, _, batch)) => batch.push(arrival),
                None => batches.push((role, headers_only, vec![arrival])),
            }
        }
        for (role, headers_only, arrivals) in batches {
            report.headers_fetched += arrivals.len();
            let stored = self
                .keep(role, arrivals, headers_only, now)
                .await
                .inspect_err(|e| {
                    report.stopped_by(e);
                })?;
            report.unreadable(&self.mailbox, stored.unreadable);
            report.arrived.extend(first_stored(&stored.patch));
        }
        self.write(seen, Vec::new(), now).await
    }

    async fn keep(
        &self,
        role: MailboxRole,
        arrivals: Vec<Arrival>,
        headers_only: bool,
        now: Timestamp,
    ) -> Result<crate::runtime::Absorbed, RuntimeError> {
        absorb_counted(
            &self.store,
            self.account.clone(),
            Destination {
                mailbox: self.mailbox.clone(),
                role,
            },
            None,
            arrivals,
            headers_only,
            now,
        )
        .await
    }

    /// Download and store the bodies of the newest messages held without one.
    pub async fn bodies(
        &self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        // What the window is showing first, and nothing it is fetching for itself.
        let mut read = self.store.read().await?;
        let (backlog, _) = crate::runtime::wanted::backlog(
            &self.wanted,
            &mut read,
            &self.mailbox,
            None,
            budget as u32,
        )
        .await?;
        drop(read);
        for batch in backlog.chunks(WHOLE_AT_ONCE) {
            let Got { got, end } = pull.fetch(batch, Depth::Whole, cancel).await;
            let arrivals: Vec<Arrival> = got
                .into_iter()
                .filter_map(|m| match m.bytes {
                    Bytes::Whole(raw) => Some(Arrival {
                        remote: m.remote,
                        raw,
                    }),
                    Bytes::None | Bytes::Headers(_) => None,
                })
                .collect();
            report.bodies_fetched += arrivals.len();
            // Every one of these is already held and keeps its role: a body arriving says nothing
            // about where a message is filed, and `Archive` is the one role the store never
            // refiles an arrival for (`filing::after_arrival` moves only into the inbox).
            let stored = self
                .keep(MailboxRole::Archive, arrivals, false, now)
                .await?;
            report.unreadable(&self.mailbox, stored.unreadable);
            end?;
        }
        Ok(())
    }

    /// Search the server for `filter`, and keep the headers of what it finds. A message whose
    /// server gives no headers apart is left there: a search never fetches a body.
    pub async fn search(
        &mut self,
        pull: &dyn Pull,
        search: &dyn Search,
        filter: &Filter,
        labels: &[(LabelId, String)],
        now: Timestamp,
    ) -> Result<Searched, RuntimeError> {
        self.folders(pull, now).await?;
        // A relative date (`newer:7d`) is fixed against the clock first: a server has no clause
        // that counts back from its own.
        let (found, total) = match search.search(&filter.at(now), labels, SERVER_HITS).await? {
            Hits::Unsaid(unsaid) => return Ok(Searched::Unsaid(unsaid)),
            Hits::Found { newest, total } => (newest, total),
        };
        let held = self.held_at(&found).await?;
        let wanted: Vec<RemoteRef> = found
            .iter()
            .filter(|r| !held.iter().any(|(h, _)| h == *r))
            .cloned()
            .collect();
        let mut report = SyncReport::default();
        self.headers(
            pull,
            &CancellationToken::new(),
            &wanted,
            Depth::Headers { or_whole: false },
            now,
            &mut report,
        )
        .await?;
        let mut write = self.store.write().await?;
        message::mark_found(&mut write, &self.account, &report.arrived, now).await?;
        write.commit().await?;
        let mut hits = ServerHits {
            fetched: report.arrived.len(),
            more: total.saturating_sub(found.len() as u64),
            ..ServerHits::default()
        };
        hits.hold(self.held_at(&found).await?.into_iter().map(|(_, id)| id));
        Ok(Searched::Found(hits))
    }

    /// Which of `at` are held here, and the message each is.
    async fn held_at(&self, at: &[RemoteRef]) -> Result<Vec<(RemoteRef, MessageId)>, RuntimeError> {
        let mut read = self.store.read().await?;
        Ok(remote::held_at(&mut read, &self.account, at).await?)
    }

    fn nothing(&self) -> Ingest {
        Ingest {
            mailbox: self.mailbox.clone(),
            validity: UidValidity::Same,
            cursor: None,
            messages: Vec::new(),
            flags: Vec::new(),
            flag_colors: Vec::new(),
            labels: Vec::new(),
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: Vec::new(),
        }
    }

    async fn ingest(&self, ingest: Ingest, now: Timestamp) -> Result<(), RuntimeError> {
        crate::write::ingest(&self.store, &self.account, ingest, &[], now).await?;
        Ok(())
    }

    /// Write what the server said of messages held here, and which are gone.
    async fn write(
        &self,
        seen: Vec<Seen>,
        gone: Vec<RemoteRef>,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        if seen.is_empty() && gone.is_empty() {
            return Ok(());
        }
        let mut ingest = Ingest {
            gone,
            ..self.nothing()
        };
        let mut filed = Vec::new();
        for Seen {
            remote,
            read,
            star,
            hue,
            labels,
            role,
        } in seen
        {
            ingest.flags.push((remote.clone(), read, star));
            ingest.flag_colors.push((remote.clone(), hue));
            ingest.label_names.push((remote.clone(), labels));
            filed.push((remote, role));
        }
        self.ingest(ingest, now).await?;
        let mut write = self.store.write().await?;
        crate::write::refile(&mut write, &self.account, &filed, now).await?;
        write.commit().await?;
        Ok(())
    }

    /// Drain the outbox into `report`, stopping at the first failure so nothing overtakes it.
    pub async fn drain(
        &mut self,
        pull: &dyn Pull,
        server: &dyn Remote,
        outgoing: &dyn Submit,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let due = {
            let mut read = self.store.read().await?;
            outbox::due(&mut read, &self.account, now).await?
        };
        if !due.is_empty() && self.caps.is_none() {
            self.folders(pull, now).await?;
        }
        for entry in due {
            let id = entry.id;
            // Addressed as it is reached: one before it may have moved its messages.
            let dispatch = {
                let mut read = self.store.read().await?;
                dispatched(&mut read, id).await?
            };
            let op = match dispatch {
                Dispatch::Send(op) => op,
                Dispatch::Wait => continue,
                Dispatch::Moot => {
                    settle(&self.store, &self.account, id, Settle::Ok, now).await?;
                    continue;
                }
                Dispatch::Lost(reason) => {
                    given_up(&self.store, &self.account, id, reason, now, report).await?;
                    continue;
                }
            };
            if let ProtoOp::Submit { draft, .. } = &op {
                sending::mark_draft(&self.store, *draft, SendState::Sending, now).await;
            }
            let folders = matches!(op, ProtoOp::Folder(_));
            let attempt = self.attempt(server, outgoing, &op, cancel, now).await;
            let halt = self.settled(id, &op, attempt, now, report).await?;
            if folders {
                self.listed = None;
            }
            if halt {
                break;
            }
        }
        let mut read = self.store.read().await?;
        report.still_queued = outbox::due(
            &mut read,
            &self.account,
            now + jiff::SignedDuration::from_hours(24 * 365),
        )
        .await
        .or_log("the entries still queued could not be counted")
        .map_or(0, |due| due.len());
        Ok(())
    }

    /// Do `op`: what the server did of it, and how it ended.
    async fn attempt(
        &self,
        server: &dyn Remote,
        outgoing: &dyn Submit,
        op: &ProtoOp,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> (Vec<Did>, Result<(), RuntimeError>) {
        if let ProtoOp::Submit {
            raw,
            mail_from,
            rcpt_to,
            delivery,
            ..
        } = op
        {
            let sent = async {
                let frozen = self.blob(raw).await?;
                let raw =
                    email_headers::date::replace(&frozen, crate::runtime::crypto::instant(now));
                let resent = email_headers::date::is_resent(&raw);
                let letter = Letter {
                    raw,
                    mail_from: mail_from.clone(),
                    rcpt_to: rcpt_to.clone(),
                    delivery: *delivery,
                };
                outgoing
                    .submit(letter, cancel)
                    .await
                    .map_err(|e| sending::redirect_refused(e.into(), resent))
            };
            return (Vec::new(), sent.await.map(drop));
        }
        match self.action(op).await {
            Ok(Some(action)) => {
                let Got { got, end } = server.carry_out(action, cancel).await;
                (got, end.map_err(RuntimeError::from))
            }
            // Nothing to put there, nothing done.
            Ok(None) => (Vec::new(), Ok(())),
            Err(e) => (Vec::new(), Err(e)),
        }
    }

    /// Settle entry `id` by what the server did. Whether the drain stops here.
    async fn settled(
        &self,
        id: OutboxId,
        op: &ProtoOp,
        (did, end): (Vec<Did>, Result<(), RuntimeError>),
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<bool, RuntimeError> {
        let settled = match &end {
            Ok(()) => sending::settle(op, self.login, Outcome::Accepted, now),
            Err(error) => {
                let done = match error.retry() {
                    Retry::Fatal => self.done(&did).await?,
                    _ => Vec::new(),
                };
                let said = format!(
                    "Done only in part: the server did this for {} of the messages and refused \
                     the rest ({error}). What it did is kept here, and the rest has been undone.",
                    done.len()
                );
                let outcome = Outcome::Refused { error, done, said };
                sending::settle(op, self.login, outcome, now)
            }
        };
        if let Some(heard) = &settled.heard {
            report.saw(heard);
        }
        report.needs_attention.extend(settled.notes.iter().cloned());
        for step in settled.then {
            match step {
                Then::SettleRow(row) => {
                    settle(&self.store, &self.account, id, row, now).await?;
                }
                Then::KeepUpload => {
                    let kept = did.iter().find_map(|d| match d {
                        Did::Kept(Some(remote)) => Some(remote.clone()),
                        _ => None,
                    });
                    if let (Some(remote), ProtoOp::Append { .. }) = (kept, op) {
                        report.appended += 1;
                        if let Err(e) = self.keep_appended(op, remote, now).await {
                            report.needs_attention.push(format!(
                                "uploaded, but not kept here until the next sync: {e}"
                            ));
                        }
                    }
                }
                // The server files the copy of what it sends, and a sync reads it back.
                Then::KeepSentCopy => {}
                Then::Mark(draft, mark) => {
                    sending::mark_draft(&self.store, draft, mark.state(None), now).await;
                }
                Then::DropDraftCopies(draft) => {
                    if let Err(e) = self.drop_draft_copies(draft, now).await {
                        report.needs_attention.push(format!(
                            "sent, but its draft may still be in Drafts on the server: {e}"
                        ));
                    }
                }
            }
        }
        report.submitted += usize::from(settled.submitted);
        report.outbox_settled += usize::from(settled.settled);
        Ok(settled.halt)
    }

    /// The messages the server has the change for.
    async fn done(&self, did: &[Did]) -> Result<Vec<MessageId>, RuntimeError> {
        let at: Vec<RemoteRef> = did
            .iter()
            .filter_map(|d| match d {
                Did::Changed(at) => Some(at.clone()),
                Did::Kept(_) => None,
            })
            .collect();
        let held = self.held_at(&at).await?;
        Ok(held.into_iter().map(|(_, id)| id).collect())
    }

    /// `op` as a backend is asked it, or `None` when there is nothing to do.
    async fn action(&self, op: &ProtoOp) -> Result<Option<Action>, RuntimeError> {
        Ok(Some(match op.clone() {
            ProtoOp::SetFlags {
                remotes,
                read,
                star,
            } => Action::Flags {
                remotes,
                read,
                star,
            },
            ProtoOp::SetFlag { remotes, hue } => Action::Hue { remotes, hue },
            ProtoOp::AddKeyword { remotes, keyword } => Action::Keyword { remotes, keyword },
            ProtoOp::SetMailbox { remotes, role } => Action::Role { remotes, role },
            ProtoOp::SetLabels {
                remotes,
                add,
                remove,
            } => Action::Labels {
                remotes,
                add,
                remove,
            },
            ProtoOp::File { remotes, folder } => Action::File { remotes, folder },
            ProtoOp::Copy { remotes, folder } => Action::Copy { remotes, folder },
            ProtoOp::Expunge { remotes } => Action::Expunge { remotes },
            ProtoOp::Destroy { remotes } => Action::Destroy { remotes },
            ProtoOp::Folder(work) => Action::Folder(work),
            ProtoOp::Append {
                mailbox,
                flags,
                date,
                raw,
            } => Action::Append {
                folder: mailbox.path,
                flags,
                date,
                raw: self.blob(&raw).await?,
            },
            ProtoOp::KeepDraft {
                draft,
                mailbox,
                message_id,
            } => {
                // Made from the draft as it stands now.
                let mut read = self.store.read().await?;
                let copy = crate::runtime::server_drafts::copy(&mut read, draft).await?;
                let Some(raw) = copy else {
                    return Ok(None);
                };
                Action::Draft {
                    folder: mailbox.path,
                    message_id,
                    raw: Some(raw),
                }
            }
            ProtoOp::DropDraft {
                mailbox,
                message_id,
                ..
            } => Action::Draft {
                folder: mailbox.path,
                message_id,
                raw: None,
            },
            other => {
                return Err(NetError::Unsupported(format!(
                    "an account's outbox does not hold {other:?}"
                ))
                .into());
            }
        }))
    }

    async fn blob(&self, raw: &mail_domain::BlobHash) -> Result<Vec<u8>, RuntimeError> {
        let mut read = self.store.read().await?;
        Ok(crate::read::blob(&mut read, raw).await?)
    }

    /// Queue the removal of a sent draft's copies from the server's Drafts mailbox
    /// ([`crate::runtime::server_drafts`]), where the server has one.
    async fn drop_draft_copies(
        &self,
        draft: mail_domain::DraftId,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let Some(path) = self
            .caps
            .as_ref()
            .and_then(|caps| caps.folders.path(MailboxRole::Drafts))
        else {
            return Ok(());
        };
        let mut write = self.store.write().await?;
        let Some(draft) = crate::read::draft(&mut write, draft).await? else {
            // Deleted while it was on its way: nothing here names its copies any more.
            return Ok(());
        };
        let mailbox = MailboxRef {
            account: self.account.clone(),
            path: path.to_owned(),
        };
        crate::runtime::server_drafts::queue_drop(&mut write, &draft, mailbox, now).await?;
        write.commit().await?;
        Ok(())
    }

    /// Keep a message just uploaded by `op`, at the address the server gave it.
    async fn keep_appended(
        &self,
        op: &ProtoOp,
        remote: RemoteRef,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let ProtoOp::Append {
            mailbox,
            flags,
            raw,
            ..
        } = op
        else {
            return Ok(());
        };
        let flags: &[SystemFlag] = flags;
        let role = self.caps.as_ref().map_or(MailboxRole::Archive, |caps| {
            caps.folders.filed_as(&mailbox.path)
        });
        crate::runtime::assemble::appended(
            &self.store,
            self.account.clone(),
            Destination {
                mailbox: self.mailbox.clone(),
                role,
            },
            remote,
            self.blob(raw).await?,
            flags,
            now,
        )
        .await?;
        Ok(())
    }
}
