//! Carrying between a server and the store: what is wanted, what is saved and in what order.
//!
//! It knows [`mail_backends`]'s traits and no protocol. A page is saved before the next is asked
//! for, and the cursor last; an action's reply is settled by what the server did, whole or not.

mod decide;
mod looks;
mod partial;

pub use looks::PartBudget;

use crate::runtime::assemble::{Arrival, Destination, Keep, absorb_counted};
use crate::runtime::drafts;
use crate::runtime::pass::{
    self, dispatched, first_stored, given_up, hold_folder, keep_server_sizes, settle,
};
use crate::runtime::search::{SERVER_HITS, Searched, ServerHits};
use crate::runtime::sending::{self, Begun, Login, Outcome, SentCopy, SentMail, Then};
use crate::runtime::turn::turn;
use crate::runtime::wanted::{UNREADABLE_RETRY, Wanted, by_band, header_slice};
use crate::runtime::{Logged, RuntimeError, SyncReport};
use crate::write::Came;
use jiff::Timestamp;
use mail_backends::{
    Action, Bytes, Depth, Did, Got, Hits, Letter, Named, Next, Pull, Put, Remote, Search, Seen,
    Start, Submit,
};
use mail_domain::archive::Placement;
use mail_domain::{
    AccountCaps, AccountId, AccountPlan, Filter, Ingest, LabelId, MailboxRef, MailboxRole,
    MessageId, OutboxId, ProtoOp, RemoteRef, Retry, Retryable, SyncCursor, UidValidity,
};
use mail_logic::dispatch::Dispatch;
use mail_net::NetError;
use mail_proto::backend::imap::move_target;
use mail_proto::{ProtoError, Refusal};
use mail_store::outbox::Settle;
use mail_store::{Store, account, folder, outbox, remote};
use std::collections::{HashMap, HashSet};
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
    /// How large the last listing said each message it named is.
    pub sizes: HashMap<RemoteRef, u64>,
    /// How far back bodies are fetched by themselves. `None` for all the way.
    pub since: Option<Timestamp>,
    /// The mailboxes synced in full since the last drain: the folders a message moved without a
    /// word of where has been looked for in ([`remote::unplaced::pass`]).
    pub synced: Vec<String>,
    /// How the account receives and sends, which say who files the copy of a message sent and
    /// whether the server keeps the copies of drafts a client uploads.
    pub plan: AccountPlan,
}

/// What the changes since the last pass came to.
struct Changed {
    /// Where they end, unless the server could not say.
    cursor: Option<SyncCursor>,
    named: Vec<Named>,
    /// How many messages the server holds, where it says.
    holds: Option<u64>,
    /// The server no longer knew the cursor, so what is held here may be out of date.
    expired: bool,
}

/// How far an attempt on an entry got.
struct Attempt {
    did: Vec<Did>,
    /// The messages of `did`.
    done: Vec<MessageId>,
    end: Result<(), RuntimeError>,
}

impl Attempt {
    /// Ended so, with nothing done to any message.
    fn ended(end: Result<(), RuntimeError>) -> Self {
        Self {
            did: Vec::new(),
            done: Vec::new(),
            end,
        }
    }
}

/// What settling an entry came to.
struct Went {
    /// The drain stops here.
    halt: bool,
    /// It queued something of its own.
    queued: bool,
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
    pub async fn folders(
        &mut self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let Some(listing) = pull.folders(self.listed.as_deref(), cancel, now).await? else {
            return Ok(());
        };
        let mut write = self.store.write().await?;
        if let Some(listed) = listing.folders {
            // As the server gave it, with the folder work still queued laid over it.
            let work = outbox::folder_work(&mut write, &self.account).await?;
            let folders: Vec<folder::Listed> =
                mail_domain::folder::layered(self.account.clone(), listed, &work)
                    .into_iter()
                    .map(|folder| folder::Listed {
                        role: listing.caps.folders.role(&folder.path),
                        folder,
                    })
                    .collect();
            folder::replace_listing(&mut write, &self.account, &folders).await?;
        }
        account::put_caps(&mut write, &self.account, &listing.caps).await?;
        if let Some(limit) = sending::stated(&listing.send_limit) {
            account::put_send_limit(&mut write, &self.account, limit).await?;
        }
        write.commit().await?;
        self.listed = listing.version;
        // Read back with the folders the person picked over the server's, to file by.
        let mut read = self.store.read().await?;
        self.caps = account::caps(&mut read, &self.account).await?;
        Ok(())
    }

    /// The stored cursor, if the mailbox has one.
    pub async fn cursor(&self) -> Result<Option<SyncCursor>, RuntimeError> {
        let mut read = self.store.read().await?;
        Ok(mail_store::sync::cursor(&mut read, &self.mailbox).await?)
    }

    /// Where a message in this mailbox is filed when the server says nothing but the folder it is
    /// in. For one the store knows no folder for that is `Archive`, which moves nothing.
    pub fn filed(&self, mailbox: &MailboxRef) -> MailboxRole {
        self.caps.as_ref().map_or(MailboxRole::Archive, |caps| {
            caps.folders.filed_as(&mailbox.path)
        })
    }

    /// The mailbox `remote` is held under: the folder it names, or this one where an address names
    /// none.
    fn holding(&self, remote: &RemoteRef) -> MailboxRef {
        let path = match remote {
            RemoteRef::Graph { mailbox, .. } | RemoteRef::Imap { mailbox, .. } => mailbox,
            _ => &self.mailbox.path,
        };
        MailboxRef {
            account: self.account.clone(),
            path: path.clone(),
        }
    }

    /// Follow what changed since the last pass, for a server whose pages bring the messages with
    /// them, until it has no more or `budget` messages have been met.
    ///
    /// Every page is whole when its cursor is saved, so a pass that stops part way, or is stopped,
    /// goes on from there.
    pub async fn follow(
        &self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let mut at = self.cursor().await?;
        let mut read = self.store.read().await?;
        let held = remote::held_in(&mut read, &self.mailbox).await?;
        drop(read);
        let mut held: HashSet<RemoteRef> = held.into_iter().collect();
        // Set when the server forgot the cursor, until there is a page to replace what it voids.
        let mut void = false;
        let mut met = 0;
        for _ in 0..PAGES {
            let start = at.as_ref().map_or(Start::Beginning, Start::Since);
            let page = pull.page(&self.mailbox.path, start, cancel).await?;
            let (cursor, more) = match page.next {
                Next::Since(cursor) => (cursor, true),
                Next::End { cursor, .. } => (cursor, false),
                Next::Expired if at.is_some() => {
                    (at, void) = (None, true);
                    continue;
                }
                Next::Expired | Next::Onward(_) => {
                    return Err(NetError::Unsupported(
                        "changes with no place to go on from".to_owned(),
                    )
                    .into());
                }
            };
            if std::mem::take(&mut void) {
                // Every address held here is stale. The messages stay, and the pages that follow
                // give each its address again.
                let reset = Ingest {
                    validity: UidValidity::Reset,
                    ..self.nothing()
                };
                crate::write::relisting(&self.store, &self.mailbox).await?;
                self.ingest(reset, now).await?;
                held.clear();
            }
            met += page.came.len() + page.gone.len();
            // One held already came again because something about it changed: its state, below.
            let (new, known): (Vec<_>, Vec<_>) = page
                .came
                .into_iter()
                .partition(|message| held.insert(message.remote.clone()));
            self.absorb(new, Came::Arrived, now, report).await?;
            let mut seen = page.seen;
            seen.extend(known.into_iter().filter_map(|message| message.seen));
            let moved = (at.as_ref() != Some(&cursor)).then(|| cursor.clone());
            self.write(seen, page.gone, moved, now).await?;
            at = Some(cursor);
            if !more {
                crate::write::relisted(&self.store, &self.mailbox, now).await?;
            }
            if !more || met >= budget {
                break;
            }
        }
        Ok(())
    }

    /// What changed, what is missing, and the headers of what is new, at most `budget` of them:
    /// for a server whose pages only name messages.
    pub async fn sync(
        &mut self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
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
        let named = changed.named.iter().map(|named| &named.remote);
        let new: HashSet<&RemoteRef> = named.filter(|r| !held.contains(r)).collect();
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
            let on_server: HashSet<&RemoteRef> = listed.iter().map(|named| &named.remote).collect();
            let (still, gone): (Vec<RemoteRef>, Vec<RemoteRef>) =
                held.iter().cloned().partition(|r| on_server.contains(r));
            self.write(Vec::new(), gone, None, now).await?;
            if changed.expired {
                let Got { got, end } = pull.fetch(&still, Depth::State, cancel).await;
                let seen = got.into_iter().filter_map(|m| m.seen).collect();
                self.write(seen, Vec::new(), None, now).await?;
                end?;
            }
            wanted.extend(listed);
            // The changes' own cursor where there is one: it is the earlier, and what changed
            // on a message held here after it is not in the listing.
            cursor = cursor.or(Some(listed_at));
        }
        // What could not be read when it was last asked for would be asked for again now, and
        // fail the same way.
        let mut read = self.store.read().await?;
        let resting =
            remote::unreadable::since(&mut read, &self.mailbox, now - UNREADABLE_RETRY).await?;
        drop(read);
        // Each address once, and none that is held or resting.
        let mut passed: HashSet<RemoteRef> = held.into_iter().chain(resting).collect();
        let mut order: Vec<(RemoteRef, u64)> = wanted
            .into_iter()
            .filter(|named| passed.insert(named.remote.clone()))
            .map(|named| (named.remote, named.size.unwrap_or(u64::MAX))) // unknown goes last
            .collect();
        by_band(&mut order);
        order.truncate(budget);
        let order: Vec<RemoteRef> = order.into_iter().map(|(remote, _)| remote).collect();
        // In slices, each kept before the next is asked for, so the list grows as the pass goes
        // and one that stops leaves the rest wanted.
        let mut rest = &order[..];
        while !rest.is_empty() {
            let (slice, later) = rest.split_at(header_slice(order.len() - rest.len(), rest.len()));
            let depth = Depth::Headers { or_whole: true };
            self.headers(pull, cancel, slice, depth, now, report)
                .await?;
            rest = later;
        }
        self.write(Vec::new(), Vec::new(), cursor, now).await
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
            self.write(page.seen, page.gone, None, now).await?;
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
    ) -> Result<(Vec<Named>, SyncCursor), RuntimeError> {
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
    pub async fn headers(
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
        self.absorb(got, Came::Arrived, now, report).await?;
        Ok(end?)
    }

    /// Store messages new here, then their flags and labels: those sit on messages that exist.
    async fn absorb(
        &self,
        messages: Vec<mail_backends::Message>,
        came: Came,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let mut batches: Vec<(Destination, bool, Vec<Arrival>)> = Vec::new();
        let mut seen = Vec::new();
        let mut sizes = Vec::new();
        for message in messages {
            let mailbox = self.holding(&message.remote);
            let role = message
                .seen
                .as_ref()
                .and_then(|seen| seen.role)
                .unwrap_or_else(|| self.filed(&mailbox));
            seen.extend(message.seen);
            sizes.extend(message.size.map(|size| (message.remote.clone(), size)));
            let (raw, headers_only) = match message.bytes {
                Bytes::None => continue,
                Bytes::Headers(raw) => (raw, true),
                Bytes::Whole(raw) => (raw, false),
            };
            let to = Destination {
                mailbox,
                role,
                came,
            };
            let arrival = Arrival {
                remote: message.remote,
                raw,
            };
            match batches
                .iter_mut()
                .find(|(d, h, _)| *d == to && *h == headers_only)
            {
                Some((_, _, batch)) => batch.push(arrival),
                None => batches.push((to, headers_only, vec![arrival])),
            }
        }
        for (to, headers_only, arrivals) in batches {
            report.headers_fetched += arrivals.len();
            let mailbox = to.mailbox.clone();
            let stored = self
                .keep(to, arrivals, headers_only, now)
                .await
                .inspect_err(|e| {
                    report.stopped_by(e);
                })?;
            report.unreadable(&mailbox, stored.unreadable);
            self.rest(&mailbox, &stored.skipped, now).await?;
            report.arrived.extend(first_stored(&stored.patch));
        }
        keep_server_sizes(&self.store, &self.account, sizes).await?;
        self.write(seen, Vec::new(), None, now)
            .await
            .inspect_err(|e| {
                report.stopped_by(e);
            })
    }

    async fn keep(
        &self,
        to: Destination,
        arrivals: Vec<Arrival>,
        headers_only: bool,
        now: Timestamp,
    ) -> Result<crate::runtime::Absorbed, RuntimeError> {
        absorb_counted(
            &self.store,
            self.account.clone(),
            to,
            None,
            arrivals,
            headers_only,
            now,
        )
        .await
    }

    /// Download and store the bodies of messages held without one, at most `budget`: what the
    /// window is showing first, and nothing it is fetching for itself.
    pub async fn bodies(
        &self,
        pull: &dyn Pull,
        cancel: &CancellationToken,
        now: Timestamp,
        budget: usize,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let mut read = self.store.read().await?;
        let (backlog, _) = crate::runtime::wanted::backlog(
            &self.wanted,
            &mut read,
            &self.mailbox,
            &self.sizes,
            self.since,
            now,
            budget as u32,
        )
        .await?;
        drop(read);
        let backlog: Vec<RemoteRef> = backlog.into_iter().map(|(remote, _)| remote).collect();
        for batch in backlog.chunks(WHOLE_AT_ONCE) {
            let Got { got, end } = pull.fetch(batch, Depth::Whole, cancel).await;
            report.bodies_fetched += self.keep_bodies(got, now, report).await?;
            end?;
        }
        Ok(())
    }

    /// [`Self::body`] of `message`, at the first of its addresses that is `mine` to read.
    pub async fn body_of(
        &self,
        pull: &dyn Pull,
        message: MessageId,
        mine: impl Fn(&RemoteRef) -> bool,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let mut read = self.store.read().await?;
        let remote = remote::addresses_of(&mut read, message)
            .await?
            .into_iter()
            .find(mine)
            .ok_or_else(|| {
                ProtoError::Unsupported(
                    "fetching a message that has no address this account can read".to_owned(),
                )
            })?;
        drop(read);
        self.body(pull, remote, cancel, now).await
    }

    /// Download and store the body of the one message at `remote`, for whoever is waiting on it.
    pub async fn body(
        &self,
        pull: &dyn Pull,
        remote: RemoteRef,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let Got { got, end } = pull.fetch(&[remote], Depth::Whole, cancel).await;
        end?;
        // One message asked for: unreadable bytes are logged where they were skipped, and the
        // window that asked shows the message as it was.
        match self
            .keep_bodies(got, now, &mut SyncReport::default())
            .await?
        {
            0 => Err(RuntimeError::Proto(ProtoError::Refused {
                kind: Refusal::Permanent,
                text: "the server no longer has that message".to_owned(),
            })),
            _ => Ok(()),
        }
    }

    /// Store whole messages, and rest those that could not be read. How many came.
    async fn keep_bodies(
        &self,
        got: Vec<mail_backends::Message>,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<usize, RuntimeError> {
        let mut folders: Vec<(MailboxRef, Vec<Arrival>)> = Vec::new();
        let mut count = 0;
        for message in got {
            let Bytes::Whole(raw) = message.bytes else {
                continue;
            };
            count += 1;
            let mailbox = self.holding(&message.remote);
            let arrival = Arrival {
                remote: message.remote,
                raw,
            };
            match folders.iter_mut().find(|(at, _)| *at == mailbox) {
                Some((_, arrivals)) => arrivals.push(arrival),
                None => folders.push((mailbox, vec![arrival])),
            }
        }
        for (mailbox, arrivals) in folders {
            let to = Destination {
                role: self.filed(&mailbox),
                mailbox: mailbox.clone(),
                came: Came::Kept,
            };
            let stored = self.keep(to, arrivals, false, now).await?;
            report.unreadable(&mailbox, stored.unreadable);
            self.rest(&mailbox, &stored.skipped, now).await?;
        }
        Ok(count)
    }

    /// Leave the messages of `mailbox` at `skipped`, which could not be read, unasked for a while,
    /// and keep that they could not be ([`mail_store::not_done`]), each counted the first time.
    async fn rest(
        &self,
        mailbox: &MailboxRef,
        skipped: &[RemoteRef],
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        if skipped.is_empty() {
            return Ok(());
        }
        let mut write = self.store.write().await?;
        let before = remote::unreadable::since(&mut write, mailbox, Timestamp::MIN).await?;
        let fresh = skipped.iter().filter(|at| !before.contains(at)).count();
        mail_store::not_done::keep_unreadable(&mut write, &self.account, &mailbox.path, fresh, now)
            .await?;
        remote::unreadable::mark(&mut write, &self.account, skipped, now).await?;
        write.commit().await?;
        Ok(())
    }

    /// Search the server for `filter`, and keep the headers of what it finds. A message whose
    /// server gives no headers apart is left there: a search never fetches a body.
    pub async fn search(
        &self,
        pull: &dyn Pull,
        search: &dyn Search,
        filter: &Filter,
        labels: &[(LabelId, String)],
        now: Timestamp,
    ) -> Result<Searched, RuntimeError> {
        // A relative date (`newer:7d`) is fixed against the clock first: a server has no clause
        // that counts back from its own.
        let (found, total) = match search.search(&filter.at(now), labels, SERVER_HITS).await? {
            Hits::Unsaid(unsaid) => return Ok(Searched::Unsaid(unsaid)),
            Hits::Found { found, total } => (found, total),
        };
        let at: Vec<RemoteRef> = found.iter().map(|m| m.remote.clone()).collect();
        let held = self.held_at(&at).await?;
        // What the search brought itself, and what it only named.
        let (named, came): (Vec<_>, Vec<_>) = found
            .into_iter()
            .filter(|m| !held.iter().any(|(h, _)| *h == m.remote))
            .partition(|m| matches!(m.bytes, Bytes::None));
        let named: Vec<RemoteRef> = named.into_iter().map(|m| m.remote).collect();
        let mut report = SyncReport::default();
        self.absorb(came, Came::Found, now, &mut report).await?;
        if !named.is_empty() {
            let depth = Depth::Headers { or_whole: false };
            let Got { got, end } = pull.fetch(&named, depth, &CancellationToken::new()).await;
            self.absorb(got, Came::Found, now, &mut report).await?;
            end?;
        }
        let mut hits = ServerHits {
            fetched: report.arrived.len(),
            more: total.saturating_sub(at.len() as u64),
            ..ServerHits::default()
        };
        hits.hold(self.held_at(&at).await?.into_iter().map(|(_, id)| id));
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
            reply_marks: Vec::new(),
            labels: Vec::new(),
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: Vec::new(),
        }
    }

    async fn ingest(&self, ingest: Ingest, now: Timestamp) -> Result<(), RuntimeError> {
        hold_folder(&self.store, &ingest.mailbox).await?;
        crate::write::ingest(&self.store, &self.account, ingest, &[], now).await?;
        Ok(())
    }

    /// Write what the server said of messages held here, which are gone, and the cursor it said it
    /// up to.
    async fn write(
        &self,
        seen: Vec<Seen>,
        gone: Vec<RemoteRef>,
        cursor: Option<SyncCursor>,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        self.write_as(UidValidity::Same, seen, gone, cursor, now)
            .await
    }

    /// [`Courier::write`], in a mailbox whose addresses stand as `validity` says. One write: with
    /// the addresses dropped and not yet given again, a message would have none.
    async fn write_as(
        &self,
        validity: UidValidity,
        seen: Vec<Seen>,
        gone: Vec<RemoteRef>,
        cursor: Option<SyncCursor>,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        if seen.is_empty() && gone.is_empty() && cursor.is_none() {
            return Ok(());
        }
        let mut ingest = Ingest {
            validity,
            gone,
            cursor,
            ..self.nothing()
        };
        let mut filed = Vec::new();
        for Seen {
            remote,
            read,
            star,
            hue,
            marks,
            labels,
            role,
            thread,
        } in seen
        {
            ingest
                .flag_colors
                .extend(hue.map(|hue| (remote.clone(), hue)));
            ingest.reply_marks.extend(
                marks
                    .into_iter()
                    .map(|(mark, said)| (remote.clone(), mark, said)),
            );
            ingest
                .label_names
                .extend(labels.map(|labels| (remote.clone(), labels)));
            ingest
                .provider_threads
                .extend(thread.map(|thread| (remote.clone(), thread)));
            filed.extend(role.map(|role| (remote.clone(), role)));
            ingest.flags.push((remote, read, star));
        }
        self.ingest(ingest, now).await?;
        if filed.is_empty() {
            return Ok(());
        }
        let mut write = self.store.write().await?;
        crate::write::refile(&mut write, &self.account, &filed, now).await?;
        write.commit().await?;
        Ok(())
    }

    /// Drain the outbox into `report`, in the order it was queued, stopping at the first failure
    /// so nothing overtakes it, and close what sending held open.
    ///
    /// An entry whose message has no address waits for a sync to find it, but not for ever: the
    /// syncs since the last drain are counted against every message still to be found, and once
    /// those that should have found one have not, an operation on it is refused, its change here
    /// undone, and the reason said. A drain with no sync before it counts nothing.
    pub async fn drain(
        &mut self,
        pull: &dyn Pull,
        server: &dyn Remote,
        outgoing: &dyn Submit,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let drained = self
            .drain_all(pull, server, outgoing, cancel, now, report)
            .await;
        outgoing.finish().await;
        drained
    }

    async fn drain_all(
        &mut self,
        pull: &dyn Pull,
        server: &dyn Remote,
        outgoing: &dyn Submit,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let synced = std::mem::take(&mut self.synced);
        if !synced.is_empty() {
            let mut write = self.store.write().await?;
            remote::unplaced::pass(&mut write, &self.account, &synced).await?;
            write.commit().await?;
        }
        // What sending a message queues goes in the same drain: its copy in Sent is not left
        // waiting for the next pass, nor its draft in Drafts.
        while self
            .drain_due(pull, server, outgoing, cancel, now, report)
            .await?
        {}
        Ok(())
    }

    /// One walk through what is due. Whether another is worth making at once: a message sent in
    /// this one queued something, and nothing stopped it.
    async fn drain_due(
        &mut self,
        pull: &dyn Pull,
        server: &dyn Remote,
        outgoing: &dyn Submit,
        cancel: &CancellationToken,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<bool, RuntimeError> {
        let due = {
            let mut read = self.store.read().await?;
            outbox::due(&mut read, &self.account, now).await?
        };
        if !due.is_empty() && self.caps.is_none() {
            self.folders(pull, cancel, now).await?;
        }
        let mut again = false;
        for entry in due {
            let id = entry.id;
            // Held until what the server did is written down, and the entry looked at again under
            // it: another process that empties this outbox may have got to it first.
            let _turn = turn(&self.store, &self.account, cancel).await?;
            let current = {
                let mut read = self.store.read().await?;
                outbox::get(&mut read, id).await?
            };
            match current {
                // Done there, or taken back by the person since.
                None => continue,
                Some(current) if current.superseded => continue,
                // Tried there and put off: what comes after it waits as it does here.
                Some(current) if current.next_attempt != entry.next_attempt => {
                    again = false;
                    break;
                }
                Some(_) => {}
            }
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
                    self.lost(&entry, reason, now, report).await?;
                    continue;
                }
            };
            let begun = match &op {
                ProtoOp::Submit { draft, .. } => {
                    sending::begin(&self.store, id, *draft, now).await?
                }
                _ => Begun::Now,
            };
            let folders = matches!(op, ProtoOp::Folder(_));
            let attempt = match begun {
                Begun::Now => self.attempt(server, outgoing, &op, cancel, now).await?,
                Begun::TakenBack => continue,
                Begun::Before => Attempt::ended(Err(sending::unanswered())),
            };
            let settled = self
                .settled((id, &entry.messages), &op, attempt, now, report)
                .await?;
            again |= settled.queued;
            if folders {
                self.listed = None;
            }
            if settled.halt {
                again = false;
                break;
            }
        }
        report.still_queued = still_queued(&self.store, &self.account, now).await;
        Ok(again)
    }

    /// The folder `op` moves its messages into, where folders are folders.
    fn into(&self, op: &ProtoOp) -> Option<String> {
        self.caps.as_ref().and_then(|caps| move_target(caps, op))
    }

    /// Give up on `entry`, whose message was not found where it should be: undone, but for the
    /// messages already where it was taking them.
    async fn lost(
        &self,
        entry: &outbox::Entry,
        reason: String,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        if let Some(folder) = self.into(&entry.op) {
            let mut read = self.store.read().await?;
            let done = partial::already_there(&mut read, &entry.messages, &folder).await?;
            drop(read);
            if !done.is_empty() {
                report.saw(&Retry::Fatal);
                let reason = format!(
                    "{reason} Of its messages, {} already in {folder} are left there.",
                    done.len()
                );
                report.needs_attention.push(reason.clone());
                let row = Settle::InPart { reason, done };
                settle(&self.store, &self.account, entry.id, row, now).await?;
                return Ok(());
            }
        }
        given_up(&self.store, &self.account, entry.id, reason, now, report).await
    }

    /// Do `op`, a piece at a time ([`Remote::pieces`]). What the server did of each is recorded
    /// before the next is asked for, so an app killed between them repeats none.
    async fn attempt(
        &self,
        server: &dyn Remote,
        outgoing: &dyn Submit,
        op: &ProtoOp,
        cancel: &CancellationToken,
        now: Timestamp,
    ) -> Result<Attempt, RuntimeError> {
        if let ProtoOp::Submit {
            raw,
            mail_from,
            rcpt_to,
            delivery,
            ..
        } = op
        {
            let sent = async {
                let raw = self.leaving(raw, now).await?;
                let resent = email_headers::date::is_resent(&raw);
                let letter = Letter {
                    raw,
                    mail_from: mail_from.clone(),
                    rcpt_to: rcpt_to.clone(),
                    delivery: *delivery,
                };
                let sent = outgoing.submit(letter, cancel).await;
                // Before the answer is looked at: a message refused for its size says what fits.
                let limit = outgoing.takes().await;
                sending::keep_limit(&self.store, &self.account, &limit).await;
                sent.map_err(|e| sending::redirect_refused(e.into(), resent))
            };
            return Ok(Attempt::ended(sent.await.map(drop)));
        }
        if let ProtoOp::KeepDraft { draft, .. } = op {
            return self.keep_draft(server, *draft, cancel).await;
        }
        let mut attempt = Attempt::ended(Ok(()));
        let action = match self.action(op).await {
            Ok(Some(action)) => action,
            // Nothing to put there, nothing done.
            Ok(None) => return Ok(attempt),
            Err(e) => return Ok(Attempt::ended(Err(e))),
        };
        for piece in server.pieces(action) {
            let Got { got, end } = server.carry_out(piece, cancel).await;
            attempt.done.extend(self.record(&got).await?);
            attempt.did.extend(got);
            if let Err(e) = end {
                attempt.end = Err(e.into());
                break;
            }
        }
        Ok(attempt)
    }

    /// Put a copy of `draft` in the server's Drafts folder, linked before it is asked for
    /// ([`crate::runtime::drafts`]). Nothing where the account keeps none.
    async fn keep_draft(
        &self,
        server: &dyn Remote,
        draft: mail_domain::DraftId,
        cancel: &CancellationToken,
    ) -> Result<Attempt, RuntimeError> {
        let mut attempt = Attempt::ended(Ok(()));
        let (Some(server), Some(path)) = (server.drafts(), self.drafts_folder()) else {
            return Ok(attempt);
        };
        let Some(upload) = drafts::begin_upload(&self.store, &self.account, draft).await? else {
            return Ok(attempt);
        };
        let put = server
            .put(&path, &upload.message_id, upload.raw, cancel)
            .await;
        match put {
            Ok(Put::Kept(place)) => {
                drafts::uploaded(&self.store, upload.link, upload.draft, place).await?;
            }
            Ok(Put::NotDone) => drafts::refused_upload(&self.store, upload.link).await?,
            Err(e) => {
                // A refusal put nothing there. Anything else may have, with the answer lost.
                if e.retry() == Retry::Fatal {
                    drafts::refused_upload(&self.store, upload.link).await?;
                }
                attempt.end = Err(e.into());
            }
        }
        Ok(attempt)
    }

    /// Write down what the server did: the messages it did it to.
    async fn record(&self, did: &[Did]) -> Result<Vec<MessageId>, RuntimeError> {
        let at: Vec<RemoteRef> = partial::acted_on(did).cloned().collect();
        // Read while the messages are still held where they were.
        let held = self.held_at(&at).await?;
        self.readdress(did).await?;
        Ok(held.into_iter().map(|(_, id)| id).collect())
    }

    /// Settle entry `id`, on `messages`, by what the server did.
    async fn settled(
        &self,
        (id, messages): (OutboxId, &[MessageId]),
        op: &ProtoOp,
        Attempt { did, mut done, end }: Attempt,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<Went, RuntimeError> {
        let settled = match &end {
            Ok(()) => sending::settle(op, self.login, Outcome::Accepted),
            Err(error) => {
                if error.retry() == Retry::Fatal
                    && let Some(folder) = self.into(op)
                {
                    let mut read = self.store.read().await?;
                    let there = partial::already_there(&mut read, messages, &folder).await?;
                    done.extend(
                        there
                            .into_iter()
                            .filter(|id| !done.contains(id))
                            .collect::<Vec<_>>(),
                    );
                }
                let said = partial::said(op, &did, done.len(), error);
                let outcome = Outcome::Refused { error, done, said };
                sending::settle(op, self.login, outcome)
            }
        };
        if let Some(heard) = &settled.heard {
            report.saw(heard);
        }
        report.needs_attention.extend(settled.notes.iter().cloned());
        let mut queued = false;
        for step in settled.then {
            match step {
                Then::SettleRow(Settle::Ok) if matches!(op, ProtoOp::Submit { .. }) => {
                    queued |= self.settle_sent(id, op, now, report).await?;
                }
                Then::SettleRow(row) => {
                    settle(&self.store, &self.account, id, row, now).await?;
                }
                Then::Stopped => sending::stopped(&self.store, id, now).await?,
                Then::KeepUpload => {
                    let kept = did.iter().find_map(|d| match d {
                        Did::Kept(remote) => Some(remote.clone()),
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
                Then::MarkParent(draft) => {
                    match sending::mark_parent(&self.store, draft, now).await {
                        Ok(accounts) => queued |= accounts.contains(&self.account),
                        Err(e) => report.needs_attention.push(format!(
                            "sent, but the message it answers is not marked as answered: {e}"
                        )),
                    }
                }
                Then::DropDraftCopies(draft) => {
                    if let Err(e) = self.drop_draft_copies(draft).await {
                        report.needs_attention.push(format!(
                            "sent, but its draft may still be in Drafts on the server: {e}"
                        ));
                    }
                }
            }
        }
        report.submitted += usize::from(settled.submitted);
        report.outbox_settled += usize::from(settled.settled);
        Ok(Went {
            halt: settled.halt,
            queued,
        })
    }

    /// Settle the row of the submission `op`, which the server accepted, keeping the copy of it
    /// where the server that took it does not. Whether an upload of the copy was queued.
    async fn settle_sent(
        &self,
        id: OutboxId,
        op: &ProtoOp,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<bool, RuntimeError> {
        // Sent whatever becomes of the copy: a row left unsettled over it would report as unsent
        // a message the server accepted.
        let failed = match self.sent_mail(op, now).await {
            Ok(Some(sent)) => {
                match pass::settle_sent(&self.store, &self.account, id, &sent, now).await {
                    Ok(_) => return Ok(matches!(sent.how, SentCopy::Upload(_))),
                    Err(e) => Some(e),
                }
            }
            Ok(None) => None,
            Err(e) => Some(e),
        };
        settle(&self.store, &self.account, id, Settle::Ok, now).await?;
        if let Some(e) = failed {
            report
                .needs_attention
                .push(format!("sent, but no copy kept in Sent: {e}"));
        }
        Ok(false)
    }

    /// The copy to keep of the message `op` sent; `None` where the server files its own.
    async fn sent_mail(
        &self,
        op: &ProtoOp,
        now: Timestamp,
    ) -> Result<Option<SentMail>, RuntimeError> {
        let ProtoOp::Submit { raw, rcpt_to, .. } = op else {
            return Ok(None);
        };
        let folder = self
            .caps
            .as_ref()
            .and_then(|caps| caps.folders.path(MailboxRole::Sent))
            .map(str::to_owned);
        let how = sending::sent_copy(&self.plan, folder);
        if how == SentCopy::Server {
            return Ok(None);
        }
        Ok(Some(SentMail {
            how,
            bytes: self.leaving(raw, now).await?,
            rcpt_to: rcpt_to.clone(),
        }))
    }

    /// The bytes a submission hands the server: frozen when the person pressed send, and dated
    /// when it leaves.
    async fn leaving(
        &self,
        raw: &mail_domain::BlobHash,
        at: Timestamp,
    ) -> Result<Vec<u8>, RuntimeError> {
        let frozen = self.blob(raw).await?;
        Ok(email_headers::date::replace(
            &frozen,
            crate::runtime::crypto::instant(at),
        ))
    }

    /// Keep the address the server gave each message it moved or copied, and let go of the one a
    /// message was moved from where it gave none, so what follows it waits for a sync to find it
    /// rather than go to the old one.
    async fn readdress(&self, did: &[Did]) -> Result<(), RuntimeError> {
        if !did.iter().any(|did| {
            matches!(
                did,
                Did::Moved { .. } | Did::Copied { .. } | Did::Lost { .. }
            )
        }) {
            return Ok(());
        }
        let mut write = self.store.write().await?;
        for one in did {
            match one {
                Did::Moved { from, to } => {
                    remote::remap(&mut write, &self.account, from, to).await?;
                }
                Did::Lost { from, into } => {
                    remote::unmap(&mut write, &self.account, from, into.as_deref()).await?;
                }
                Did::Copied { from, to } => {
                    remote::copied(&mut write, &self.account, from, to).await?;
                }
                Did::Changed(_) | Did::Kept(_) => {}
            }
        }
        write.commit().await?;
        Ok(())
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
            ProtoOp::SetKeyword {
                remotes,
                keyword,
                membership,
            } => Action::Keyword {
                remotes,
                keyword,
                membership,
            },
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
            ProtoOp::DropDraft {
                mailbox,
                message_id,
                ..
            } => Action::DropDraft {
                folder: mailbox.path,
                message_id,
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

    /// Have a sent draft's copies removed from the server's Drafts folder: each linked one is
    /// marked to go at the end of the drain.
    async fn drop_draft_copies(&self, draft: mail_domain::DraftId) -> Result<(), RuntimeError> {
        let mut write = self.store.write().await?;
        mail_store::draft::unwant(&mut write, draft, None).await?;
        write.commit().await?;
        Ok(())
    }

    /// Keep a message just uploaded by `op`, at the address the server gave it. With none it is
    /// kept by identity, and the sync that finds it on the server gives it one.
    async fn keep_appended(
        &self,
        op: &ProtoOp,
        remote: Option<RemoteRef>,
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
        let raw = self.blob(raw).await?;
        // Filed as the folder it was put in says, whichever mailbox its address is held under.
        let role = self.filed(mailbox);
        let Some(remote) = remote else {
            let placement = Placement::new(role, flags.clone(), Vec::new());
            let mut write = self.store.write().await?;
            let kept = vec![Keep { raw, placement }];
            crate::runtime::assemble::keep(&mut write, self.account.clone(), kept, now).await?;
            write.commit().await?;
            return Ok(());
        };
        let to = Destination {
            mailbox: self.holding(&remote),
            role,
            came: Came::Kept,
        };
        crate::runtime::assemble::appended(
            &self.store,
            self.account.clone(),
            to,
            remote,
            raw,
            flags,
            now,
        )
        .await?;
        Ok(())
    }
}

/// How many entries of `account` wait in the outbox, those held for later included.
pub(crate) async fn still_queued(
    store: &Store,
    account: &AccountId,
    now: jiff::Timestamp,
) -> usize {
    async {
        let mut read = store.read().await?;
        outbox::due(
            &mut read,
            account,
            now + jiff::SignedDuration::from_hours(24 * 365),
        )
        .await
    }
    .await
    .or_log("the entries still queued could not be counted")
    .map_or(0, |due| due.len())
}

#[cfg(test)]
mod tests;
