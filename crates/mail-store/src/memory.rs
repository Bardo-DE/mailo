//! An in-memory [`Store`], for tests and for the parity proptest.
//!
//! Its query path is implemented *by calling* [`mail_domain::Filter::fit`] — never by a second
//! hand-written matcher. A second matcher would be a third implementation of the same
//! semantics, and the parity test would then be comparing two wrongs.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use account_core::AccountId;
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use mail_domain::{
    AccountCaps, Change, ChangeId, Cursor, Draft, DraftId, Filter, FollowUp, Ingest, Label,
    LabelId, MailboxRef, MatchCtx, Membership, Message, MessageId, MessageKey, Mute, OutboxId,
    Page, Patch, Pin, Property, ProtoOp, Query, ReadState, ReceiptAnswer, RemoteIntent, RemoteRef,
    Retry, SendState, Snooze, SortDir, Star, SyncCursor, Template, TemplateId, Thread, ThreadId,
    ThreadSummary, UidValidity,
};
use serde::Serialize;

use crate::{Dispatch, OutboxEntry, Settle, Store, StoreError, Swept};
use mail_domain::Term;

mod cards;
mod contacts;
mod destroyed;
mod folders;
mod found;
mod groups;
mod offline;
mod opened;
mod pgp;
mod rules;
mod smime;
mod templates;
mod views;
mod vips;

/// Everything held in memory. Cheap to construct, and never touches the disk.
#[derive(Debug, Default)]
pub struct MemoryStore {
    inner: RefCell<Inner>,
}

/// A message that could not be read, and when it was last tried.
type Tried = (mail_domain::RemoteRef, DateTime<Utc>);

#[derive(Debug, Clone)]
struct Inner {
    /// Accounts that have appeared in a write. `enqueue` refuses a resolved operation for an
    /// account that was never written, the way the SQL foreign key would.
    accounts: BTreeSet<AccountId>,
    threads: BTreeMap<ThreadId, ThreadState>,
    messages: BTreeMap<MessageId, Message>,
    /// Message identity. Many [`RemoteRef`]s may point at one entry; the key is not the ref.
    by_key: HashMap<AccountId, HashMap<MessageKey, MessageId>>,
    remotes: Vec<RemoteRow>,
    /// The size the server gave a message, where it did: `messages.server_size`.
    server_sizes: BTreeMap<MessageId, u64>,
    /// Addresses of messages deleted forever, until the server no longer lists them.
    destroyed: Vec<destroyed::DestroyedRow>,
    /// Messages a search of the server brought here, with when. Dropped with the message.
    found: BTreeMap<MessageId, (AccountId, DateTime<Utc>)>,
    /// Messages the server moved to where it did not say, until a sync finds them: the
    /// `unplaced` table, with how long each has been looked for.
    unplaced: BTreeMap<(AccountId, MessageId), crate::dispatch::Unplaced>,
    labels: BTreeMap<LabelId, Label>,
    drafts: BTreeMap<DraftId, Draft>,
    /// A composer's reminder for each draft until its message has left, as `follow_up_held` holds.
    follow_up_held: BTreeMap<DraftId, crate::FollowUpHold>,
    templates: BTreeMap<TemplateId, Template>,
    /// Saved views, by id, each with its place among them.
    views: BTreeMap<mail_domain::ViewId, (i64, mail_domain::View)>,
    /// When each conversation was last opened: History.
    opened: BTreeMap<ThreadId, DateTime<Utc>>,
    /// The VIPs, by address, each with the name they were marked with.
    vips: BTreeMap<String, Option<String>>,
    rules: BTreeMap<mail_domain::RuleId, mail_domain::Rule>,
    vacations: BTreeMap<AccountId, mail_domain::Vacation>,
    /// What each account's server turned out to support.
    caps: BTreeMap<AccountId, AccountCaps>,
    outbox: BTreeMap<OutboxId, OutboxRow>,
    /// Rows a draft's newer upload took the place of, which an attempt under way may still settle.
    replaced: BTreeSet<OutboxId>,
    next_outbox: i64,
    pending: Vec<PendingRow>,
    sync: BTreeMap<(AccountId, String), SyncCursor>,
    /// When each mailbox with a cursor was last swept, as `sync_state` holds it.
    swept: BTreeMap<(AccountId, String), Swept>,
    /// How far each mailbox with a cursor is held in full, as `sync_state.held_through` holds it.
    held_through: BTreeMap<(AccountId, String), SyncCursor>,
    /// When each message that could not be read was last tried, as the `unreadable` table holds.
    unreadable: BTreeMap<(AccountId, String), Vec<Tried>>,
    /// Every mailbox the server listed, by account and path.
    folders: BTreeMap<(AccountId, String), mail_domain::Folder>,
    /// What the user answered each message's read-receipt request. Dropped with the message,
    /// as the SQL foreign key does.
    receipts: BTreeMap<MessageId, ReceiptAnswer>,
    /// What the user last answered each message's calendar invitation. Dropped with the message.
    invites: BTreeMap<MessageId, mail_domain::InviteAnswer>,
    /// The address book, by normalised address.
    contacts: BTreeMap<String, crate::contact::learn::Row>,
    /// Messages the address book has already counted.
    counted: BTreeSet<MessageId>,
    /// Confirmed submissions whose Sent copy has not arrived yet, by fingerprint.
    sent_prints: Vec<String>,
    /// Synced address books, by collection URL.
    books: BTreeMap<String, crate::contact::AddressBook>,
    /// Contact groups, by id.
    groups: BTreeMap<crate::GroupId, crate::Group>,
    /// People's cards, by id.
    cards: BTreeMap<crate::CardId, crate::PersonCard>,
    /// What the junk filter learned each message as, with the words it was learned from.
    junk_learned: BTreeMap<MessageId, (AccountId, mail_domain::Judged, Vec<String>)>,
    /// Each word of an account's junk filter: in how many spam and how many good messages.
    junk_words: BTreeMap<(AccountId, String), (u64, u64)>,
    /// Each account's messages learned as spam and as not spam.
    junk_totals: BTreeMap<AccountId, (u64, u64)>,
    /// OpenPGP public keys, by fingerprint.
    pgp_keys: BTreeMap<mail_domain::Fingerprint, mail_domain::PgpKey>,
    /// Autocrypt peer state, by lower-cased address.
    autocrypt: BTreeMap<String, mail_domain::AutocryptPeer>,
    /// S/MIME certificates, by fingerprint.
    smime_certs: BTreeMap<mail_domain::CertFingerprint, mail_domain::SmimeCert>,
}

#[derive(Debug, Clone, Copy)]
struct ThreadState {
    snooze: Snooze,
    pin: Pin,
    mute: Mute,
    follow_up: FollowUp,
}

#[derive(Debug, Clone)]
struct RemoteRow {
    account: AccountId,
    mailbox: String,
    uidvalidity: Option<i64>,
    uid: Option<i64>,
    uidl: Option<String>,
    message: MessageId,
}

#[derive(Debug, Clone)]
struct OutboxRow {
    account: AccountId,
    op: ProtoOp,
    /// The messages it is about, addressed again when it is sent. Empty when it names none.
    messages: Vec<MessageId>,
    undo: Patch,
    /// The act that queued it: the id of the patch it applied.
    forward: Option<mail_domain::UndoId>,
    attempts: u32,
    next_attempt: DateTime<Utc>,
}

#[derive(Debug, Clone)]
struct PendingRow {
    message: MessageId,
    outbox: OutboxId,
    changes: Vec<Change>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            accounts: BTreeSet::new(),
            threads: BTreeMap::new(),
            messages: BTreeMap::new(),
            by_key: HashMap::new(),
            remotes: Vec::new(),
            server_sizes: BTreeMap::new(),
            destroyed: Vec::new(),
            found: BTreeMap::new(),
            unplaced: BTreeMap::new(),
            labels: BTreeMap::new(),
            drafts: BTreeMap::new(),
            follow_up_held: BTreeMap::new(),
            templates: BTreeMap::new(),
            views: BTreeMap::new(),
            opened: BTreeMap::new(),
            vips: BTreeMap::new(),
            rules: BTreeMap::new(),
            vacations: BTreeMap::new(),
            caps: BTreeMap::new(),
            outbox: BTreeMap::new(),
            replaced: BTreeSet::new(),
            // SQLite rowids start at 1. Matching that keeps insertion order obvious in tests.
            next_outbox: 1,
            pending: Vec::new(),
            sync: BTreeMap::new(),
            swept: BTreeMap::new(),
            held_through: BTreeMap::new(),
            unreadable: BTreeMap::new(),
            folders: BTreeMap::new(),
            receipts: BTreeMap::new(),
            invites: BTreeMap::new(),
            contacts: BTreeMap::new(),
            counted: BTreeSet::new(),
            sent_prints: Vec::new(),
            books: BTreeMap::new(),
            groups: BTreeMap::new(),
            cards: BTreeMap::new(),
            junk_learned: BTreeMap::new(),
            junk_words: BTreeMap::new(),
            junk_totals: BTreeMap::new(),
            pgp_keys: BTreeMap::new(),
            autocrypt: BTreeMap::new(),
            smime_certs: BTreeMap::new(),
        }
    }
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// What `account`'s junk filter knows of `words`, as `SqliteStore::junk_counts` answers.
    pub fn junk_counts(&self, account: AccountId, words: &[String]) -> mail_domain::JunkCounts {
        let inner = self.inner.borrow();
        // An account the filter has learned nothing for has no counts.
        let (spam, ham) = inner.junk_totals.get(&account).copied().unwrap_or_default();
        let mut seen = Vec::new();
        for word in words {
            if let Some((s, h)) = inner.junk_words.get(&(account.clone(), word.clone()))
                && !seen.iter().any(|(w, _, _): &(String, u64, u64)| w == word)
            {
                seen.push((word.clone(), *s, *h));
            }
        }
        mail_domain::JunkCounts {
            spam,
            ham,
            words: seen,
        }
    }
}

impl Store for MemoryStore {
    fn threads(
        &self,
        query: &Query,
        now: DateTime<Utc>,
    ) -> Result<Page<ThreadSummary>, StoreError> {
        self.inner.borrow().threads(query, now)
    }

    fn count(&self, filter: &Filter, now: DateTime<Utc>) -> Result<u64, StoreError> {
        Ok(self.inner.borrow().matching(filter, now).len() as u64)
    }

    fn terms_with_prefix(&self, prefix: &str, limit: usize) -> Result<Vec<Term>, StoreError> {
        let inner = self.inner.borrow();
        Ok(crate::memory_search::terms_with_prefix(
            inner.messages.values(),
            prefix,
            limit,
        ))
    }

    fn top_hits(
        &self,
        filter: &Filter,
        k: usize,
        window: &[ThreadId],
        now: DateTime<Utc>,
    ) -> Result<Vec<(ThreadSummary, f64)>, StoreError> {
        if crate::sql::match_needles(filter).is_empty() {
            return Ok(Vec::new());
        }
        let rows = self.inner.borrow().matching(filter, now);
        let windowed = rows
            .into_iter()
            .filter(|summary| window.contains(&summary.id))
            .collect();
        Ok(crate::memory_search::order_by_last_date(windowed, k))
    }

    fn thread(&self, id: ThreadId) -> Result<Thread, StoreError> {
        let inner = self.inner.borrow();
        let summary = inner.summary_of(id).ok_or(StoreError::NoThread(id))?;
        let messages = inner.messages_of(id).into_iter().map(|m| m.id).collect();
        Ok(Thread { summary, messages })
    }

    fn unfetched_in(
        &self,
        mailbox: &MailboxRef,
        since: Option<DateTime<Utc>>,
        limit: u32,
    ) -> Result<Vec<RemoteRef>, StoreError> {
        let inner = self.inner.borrow();
        let mut with_dates: Vec<(DateTime<Utc>, MessageId, RemoteRef)> = Vec::new();
        for m in inner.messages.values() {
            if !matches!(m.body, mail_domain::Body::Absent) || since.is_some_and(|at| m.date < at) {
                continue;
            }
            let Some(row) = inner.remotes.iter().find(|row| {
                row.message == m.id && row.account == mailbox.account && row.mailbox == mailbox.path
            }) else {
                continue;
            };
            with_dates.push((m.date, m.id, row_to_remote(row)?));
        }
        with_dates.sort_by_key(|(date, id, _)| std::cmp::Reverse((*date, id.to_string())));
        Ok(with_dates
            .into_iter()
            .map(|(_, _, remote)| remote)
            .take(limit as usize)
            .collect())
    }

    fn unfetched_in_threads(
        &self,
        mailbox: &MailboxRef,
        threads: &[ThreadId],
        limit: u32,
    ) -> Result<Vec<(ThreadId, RemoteRef)>, StoreError> {
        let inner = self.inner.borrow();
        let mut with_dates: Vec<(DateTime<Utc>, MessageId, ThreadId, RemoteRef)> = Vec::new();
        for m in inner.messages.values() {
            if !matches!(m.body, mail_domain::Body::Absent) || !threads.contains(&m.thread) {
                continue;
            }
            let Some(row) = inner.remotes.iter().find(|row| {
                row.message == m.id && row.account == mailbox.account && row.mailbox == mailbox.path
            }) else {
                continue;
            };
            with_dates.push((m.date, m.id, m.thread, row_to_remote(row)?));
        }
        with_dates.sort_by_key(|(date, id, _, _)| std::cmp::Reverse((*date, id.to_string())));
        Ok(with_dates
            .into_iter()
            .map(|(_, _, thread, remote)| (thread, remote))
            .take(limit as usize)
            .collect())
    }

    fn cursor(&self, mailbox: &MailboxRef) -> Result<Option<SyncCursor>, StoreError> {
        // `sync` has held this since the store was written; nothing had ever read it back.
        Ok(self
            .inner
            .borrow()
            .sync
            .get(&(mailbox.account.clone(), mailbox.path.clone()))
            .cloned())
    }

    fn swept(&self, mailbox: &MailboxRef) -> Result<Swept, StoreError> {
        Ok(self
            .inner
            .borrow()
            .swept
            .get(&(mailbox.account.clone(), mailbox.path.clone()))
            .copied()
            .unwrap_or(Swept {
                flags: None,
                expunges: None,
            }))
    }

    fn mark_flags_swept(&self, mailbox: &MailboxRef, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.inner
            .borrow_mut()
            .mark_swept(mailbox, |s| s.flags = Some(at));
        Ok(())
    }

    fn mark_expunges_swept(
        &self,
        mailbox: &MailboxRef,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.inner
            .borrow_mut()
            .mark_swept(mailbox, |s| s.expunges = Some(at));
        Ok(())
    }

    fn held_through(&self, mailbox: &MailboxRef) -> Result<Option<SyncCursor>, StoreError> {
        Ok(self
            .inner
            .borrow()
            .held_through
            .get(&(mailbox.account.clone(), mailbox.path.clone()))
            .cloned())
    }

    fn mark_held_through(
        &self,
        mailbox: &MailboxRef,
        through: &SyncCursor,
    ) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        let key = (mailbox.account.clone(), mailbox.path.clone());
        // Only a mailbox that has a cursor, as the column lives on its `sync_state` row.
        if inner.sync.contains_key(&key) {
            inner.held_through.insert(key, through.clone());
        }
        Ok(())
    }

    fn unreadable_since(
        &self,
        mailbox: &MailboxRef,
        since: DateTime<Utc>,
    ) -> Result<Vec<mail_domain::RemoteRef>, StoreError> {
        Ok(self
            .inner
            .borrow()
            .unreadable
            .get(&(mailbox.account.clone(), mailbox.path.clone()))
            .into_iter()
            .flatten()
            .filter(|(_, tried)| *tried >= since)
            .map(|(remote, _)| remote.clone())
            .collect())
    }

    fn mark_unreadable(
        &self,
        mailbox: &MailboxRef,
        remotes: &[mail_domain::RemoteRef],
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        let tried = inner
            .unreadable
            .entry((mailbox.account.clone(), mailbox.path.clone()))
            .or_default();
        for remote in remotes {
            tried.retain(|(held, _)| held != remote);
            tried.push((remote.clone(), at));
        }
        Ok(())
    }

    fn server_sizes_at(
        &self,
        account: AccountId,
        remotes: &[mail_domain::RemoteRef],
    ) -> Result<Vec<(mail_domain::RemoteRef, u64)>, StoreError> {
        let inner = self.inner.borrow();
        Ok(inner
            .held_at(account, remotes)
            .into_iter()
            .filter_map(|(remote, message)| {
                inner
                    .server_sizes
                    .get(&message)
                    .filter(|size| **size > 0)
                    .map(|size| (remote, *size))
            })
            .collect())
    }

    fn put_caps(
        &self,
        account: AccountId,
        caps: &AccountCaps,
        _now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.inner.borrow_mut().caps.insert(account, caps.clone());
        Ok(())
    }

    fn remote_refs(&self, mailbox: &MailboxRef) -> Result<Vec<RemoteRef>, StoreError> {
        let inner = self.inner.borrow();
        inner
            .remotes
            .iter()
            .filter(|row| row.account == mailbox.account && row.mailbox == mailbox.path)
            .map(row_to_remote)
            .chain(inner.destroyed_in(mailbox)?.into_iter().map(Ok))
            .collect()
    }

    fn remap(
        &self,
        account: AccountId,
        from: &RemoteRef,
        to: &RemoteRef,
    ) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        inner.remap_destroyed(account.clone(), from, to);
        let Some(message) = inner.message_by_remote(account.clone(), from) else {
            return Ok(());
        };
        inner.remove_remote(account.clone(), from);
        inner.map_remote(account, to, message);
        Ok(())
    }

    fn copied(
        &self,
        account: AccountId,
        from: &RemoteRef,
        to: &RemoteRef,
    ) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        let Some(message) = inner.message_by_remote(account.clone(), from) else {
            return Ok(());
        };
        // As `SqliteStore`: an address a sync mapped first stays as it is.
        if inner.message_by_remote(account.clone(), to).is_none() {
            inner.map_remote(account, to, message);
        }
        Ok(())
    }

    fn unmap(
        &self,
        account: AccountId,
        remote: &RemoteRef,
        into: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        inner.forget_destroyed(account.clone(), remote);
        let Some(message) = inner.message_by_remote(account.clone(), remote) else {
            return Ok(());
        };
        inner.remove_remote(account.clone(), remote);
        // As `SqliteStore`: still on the server, only not known where until a sync finds it.
        if !inner
            .remotes
            .iter()
            .any(|row| row.account == account && row.message == message)
        {
            inner.unplaced.insert(
                (account, message),
                crate::dispatch::Unplaced {
                    mailbox: into.map(str::to_owned),
                    syncs: 0,
                    passes: 0,
                },
            );
        }
        Ok(())
    }

    fn unplaced_pass(&self, account: AccountId, synced: &[String]) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        for ((of, _), unplaced) in inner.unplaced.iter_mut() {
            if *of == account {
                unplaced.after_pass(synced);
            }
        }
        Ok(())
    }

    fn placed(&self, message: MessageId) -> Result<Vec<mail_domain::Placed>, StoreError> {
        let inner = self.inner.borrow();
        if !inner.messages.contains_key(&message) {
            return Err(StoreError::NoMessage(message));
        }
        Ok(inner.placed_of(message))
    }

    fn placing(&self, message: MessageId) -> Result<mail_domain::Placing, StoreError> {
        let inner = self.inner.borrow();
        if !inner.messages.contains_key(&message) {
            return Err(StoreError::NoMessage(message));
        }
        Ok(inner.placing_of(message))
    }

    fn unplaced_into(
        &self,
        account: AccountId,
        message: MessageId,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .inner
            .borrow()
            .unplaced
            .get(&(account, message))
            .and_then(|unplaced| unplaced.mailbox.clone()))
    }

    fn remotes_of(&self, message: MessageId) -> Result<Vec<RemoteRef>, StoreError> {
        let inner = self.inner.borrow();
        if !inner.messages.contains_key(&message) {
            return Err(StoreError::NoMessage(message));
        }
        inner
            .remotes
            .iter()
            .filter(|row| row.message == message)
            .map(row_to_remote)
            .collect()
    }

    fn hold_part(
        &self,
        message: MessageId,
        section: &mail_domain::Section,
        blob: mail_domain::BlobId,
        size: u64,
    ) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        let stored = inner
            .messages
            .get_mut(&message)
            .ok_or(StoreError::NoMessage(message))?;
        crate::sqlite::held(&mut stored.attachments, message, section, blob, size)
    }

    fn remote_parts_in(
        &self,
        mailbox: &MailboxRef,
        limit: u32,
    ) -> Result<Vec<crate::RemotePart>, StoreError> {
        Ok(self.inner.borrow().remote_parts_in(mailbox, limit))
    }

    fn offline(&self, account: AccountId) -> Result<crate::Offline, StoreError> {
        Ok(self.inner.borrow().offline(account))
    }

    fn held_at(
        &self,
        account: AccountId,
        remotes: &[RemoteRef],
    ) -> Result<Vec<(RemoteRef, MessageId)>, StoreError> {
        Ok(self.inner.borrow().held_at(account, remotes))
    }

    fn hold_server_sizes(&self, sizes: &[(MessageId, u64)]) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        for (message, size) in sizes {
            if inner.messages.contains_key(message) {
                inner.server_sizes.insert(*message, *size);
            }
        }
        Ok(())
    }

    fn mark_found(
        &self,
        account: AccountId,
        messages: &[MessageId],
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.inner.borrow_mut().mark_found(account, messages, now)
    }

    fn found_in(&self, threads: &[ThreadId]) -> Result<Vec<ThreadId>, StoreError> {
        Ok(self.inner.borrow().found_in(threads))
    }

    fn draft(&self, id: DraftId) -> Result<Draft, StoreError> {
        self.inner
            .borrow()
            .drafts
            .get(&id)
            .cloned()
            .ok_or(StoreError::NoDraft(id))
    }

    fn drafts(&self, account: AccountId) -> Result<Vec<Draft>, StoreError> {
        let inner = self.inner.borrow();
        let mut out: Vec<Draft> = inner
            .drafts
            .values()
            .filter(|d| d.account == account)
            .cloned()
            .collect();
        // Newest first, matching SQLite's `ORDER BY updated_at DESC`. The id breaks ties so
        // the order is total: two drafts saved in the same second must not swap between calls,
        // or the parity test fails intermittently and for the wrong reason.
        out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    fn set_send_state(
        &self,
        id: DraftId,
        state: &SendState,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        let draft = inner.drafts.get_mut(&id).ok_or(StoreError::NoDraft(id))?;
        draft.state = state.clone();
        draft.updated = now;
        Ok(())
    }

    fn template(&self, id: TemplateId) -> Result<Template, StoreError> {
        self.inner.borrow().template(id)
    }

    fn templates(&self, account: AccountId) -> Result<Vec<Template>, StoreError> {
        Ok(self.inner.borrow().templates_of(account))
    }

    fn put_template(&self, template: &Template) -> Result<(), StoreError> {
        self.inner.borrow_mut().put_template(template);
        Ok(())
    }

    fn delete_template(&self, id: TemplateId) -> Result<(), StoreError> {
        self.inner.borrow_mut().delete_template(id)
    }

    fn views(&self) -> Result<Vec<mail_domain::View>, StoreError> {
        Ok(self.inner.borrow().views_in_order())
    }

    fn follow_ups(&self) -> Result<Vec<ThreadSummary>, StoreError> {
        let inner = self.inner.borrow();
        let ids: Vec<ThreadId> = inner.threads.keys().copied().collect();
        Ok(crate::follow_up::in_due_order(ids.into_iter().filter_map(
            |id| inner.view(id).map(|(summary, _)| summary),
        )))
    }

    fn record_opened(&self, thread: ThreadId, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.inner.borrow_mut().record_opened(thread, at);
        Ok(())
    }

    fn opened(&self) -> Result<Vec<ThreadSummary>, StoreError> {
        Ok(self.inner.borrow().opened_in_order())
    }

    fn put_view(&self, view: &mail_domain::View) -> Result<(), StoreError> {
        self.inner.borrow_mut().put_view(view);
        Ok(())
    }

    fn delete_view(&self, id: mail_domain::ViewId) -> Result<(), StoreError> {
        self.inner.borrow_mut().delete_view(id)
    }

    fn labels(&self, account: AccountId) -> Result<Vec<Label>, StoreError> {
        Ok(self.inner.borrow().labels_of_account(account))
    }

    fn rules(&self, account: AccountId) -> Result<Vec<mail_domain::Rule>, StoreError> {
        Ok(self.inner.borrow().rules_of(account))
    }

    fn put_rule(&self, rule: &mail_domain::Rule) -> Result<(), StoreError> {
        self.inner.borrow_mut().put_rule(rule)
    }

    fn delete_rule(&self, id: mail_domain::RuleId) -> Result<(), StoreError> {
        self.inner.borrow_mut().delete_rule(id)
    }

    fn vacation(&self, account: AccountId) -> Result<Option<mail_domain::Vacation>, StoreError> {
        Ok(self.inner.borrow().vacations.get(&account).cloned())
    }

    fn put_vacation(
        &self,
        account: AccountId,
        vacation: Option<&mail_domain::Vacation>,
        _now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.inner.borrow_mut().put_vacation(account, vacation);
        Ok(())
    }

    fn message(&self, id: MessageId) -> Result<Message, StoreError> {
        let inner = self.inner.borrow();
        let mut message = inner
            .messages
            .get(&id)
            .cloned()
            .ok_or(StoreError::NoMessage(id))?;
        // `sqlite` reads `message_labels` ordered by label id. Same order here.
        message.labels.sort();
        Ok(message)
    }

    fn apply(
        &self,
        account: AccountId,
        patch: &Patch,
        _now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        inner.accounts.insert(account);
        for change in &patch.changes {
            inner.write_change(change)?;
        }
        Ok(())
    }

    fn ingest_with(
        &self,
        account: AccountId,
        ingest: Ingest,
        rows: &[mail_domain::Row],
        now: DateTime<Utc>,
    ) -> Result<crate::Ingested, StoreError> {
        self.inner.borrow_mut().ingest(account, &ingest, rows, now)
    }

    fn refile(
        &self,
        account: AccountId,
        filed: &[(RemoteRef, mail_domain::MailboxRole)],
        _now: DateTime<Utc>,
    ) -> Result<Patch, StoreError> {
        self.inner.borrow_mut().refile(account, filed)
    }

    fn import(
        &self,
        account: AccountId,
        import: mail_domain::Import,
        _now: DateTime<Utc>,
    ) -> Result<Patch, StoreError> {
        self.inner.borrow_mut().import(account, &import)
    }

    fn holds(&self, account: AccountId, key: &MessageKey) -> Result<bool, StoreError> {
        Ok(self.inner.borrow().message_by_key(account, key).is_some())
    }

    fn enqueue(
        &self,
        account: AccountId,
        intent: RemoteIntent,
        undo: &Patch,
        now: DateTime<Utc>,
    ) -> Result<Option<OutboxId>, StoreError> {
        self.inner
            .borrow_mut()
            .enqueue(account, &intent, undo, None, now)
    }

    fn commit(
        &self,
        commit: &mail_domain::Commit,
    ) -> Result<mail_domain::commit::Written, StoreError> {
        let mut inner = self.inner.borrow_mut();
        // Whole or not at all, as the SQL transaction is: what a failure leaves is what was held.
        let before = inner.clone();
        let written = inner.commit(commit);
        if written.is_err() {
            *inner = before;
        }
        written
    }

    fn outbox_due(
        &self,
        account: AccountId,
        now: DateTime<Utc>,
    ) -> Result<Vec<OutboxEntry>, StoreError> {
        self.inner.borrow().outbox_due(account, now)
    }

    fn outbox_dispatch(&self, id: OutboxId) -> Result<Dispatch, StoreError> {
        self.inner.borrow().outbox_dispatch(id)
    }

    fn outbox_next(
        &self,
        account: AccountId,
        after: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>, StoreError> {
        Ok(self
            .inner
            .borrow()
            .outbox
            .values()
            .filter(|row| row.account == account && row.attempts == 0 && row.next_attempt > after)
            .map(|row| row.next_attempt)
            .min())
    }

    fn unfetched(
        &self,
        account: AccountId,
        limit: u32,
    ) -> Result<Vec<mail_domain::RemoteRef>, StoreError> {
        let inner = self.inner.borrow();
        let mut with_dates: Vec<(chrono::DateTime<chrono::Utc>, mail_domain::RemoteRef)> = inner
            .messages
            .values()
            .filter(|m| m.account == account && matches!(m.body, mail_domain::Body::Absent))
            .filter_map(|m| {
                inner
                    .remotes
                    .iter()
                    .find(|row| row.message == m.id)
                    .and_then(|row| {
                        // The row invariant forbids an unreadable one; skipping beats inventing
                        // a ref.
                        let remote = row_to_remote(row).ok()?;
                        Some((m.date, remote))
                    })
            })
            .collect();
        with_dates.sort_by_key(|(date, _)| std::cmp::Reverse(*date));
        Ok(with_dates
            .into_iter()
            .map(|(_, remote)| remote)
            .take(limit as usize)
            .collect())
    }

    fn folders(&self, account: AccountId) -> Result<Vec<mail_domain::Folder>, StoreError> {
        Ok(self.inner.borrow().folders_of(account))
    }

    fn put_folders(
        &self,
        account: AccountId,
        listed: Vec<mail_domain::Folder>,
    ) -> Result<(), StoreError> {
        self.inner.borrow_mut().put_folders(account, listed);
        Ok(())
    }

    fn folder_contents(
        &self,
        mailbox: &MailboxRef,
    ) -> Result<mail_domain::FolderContents, StoreError> {
        Ok(self.inner.borrow().contents(mailbox))
    }

    fn outbox_settle(
        &self,
        id: OutboxId,
        settle: Settle,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.inner.borrow_mut().outbox_settle(id, settle, now)
    }

    fn receipt_answer(&self, message: MessageId) -> Result<Option<ReceiptAnswer>, StoreError> {
        Ok(self.inner.borrow().receipts.get(&message).copied())
    }

    fn answer_receipt(
        &self,
        message: MessageId,
        answer: ReceiptAnswer,
        _now: DateTime<Utc>,
    ) -> Result<ReceiptAnswer, StoreError> {
        let mut inner = self.inner.borrow_mut();
        if !inner.messages.contains_key(&message) {
            return Err(StoreError::NoMessage(message));
        }
        // The first answer stands, as `INSERT OR IGNORE` has it.
        Ok(*inner.receipts.entry(message).or_insert(answer))
    }

    fn invite_answer(
        &self,
        message: MessageId,
    ) -> Result<Option<mail_domain::InviteAnswer>, StoreError> {
        Ok(self.inner.borrow().invites.get(&message).cloned())
    }

    fn answer_invite(&self, answer: &mail_domain::InviteAnswer) -> Result<(), StoreError> {
        let mut inner = self.inner.borrow_mut();
        if !inner.messages.contains_key(&answer.message) {
            return Err(StoreError::NoMessage(answer.message));
        }
        // Replaced, as `INSERT OR REPLACE` has it.
        inner.invites.insert(answer.message, answer.clone());
        Ok(())
    }

    fn pgp_keys(&self) -> Result<Vec<mail_domain::PgpKey>, StoreError> {
        Ok(self.inner.borrow().all_pgp_keys())
    }

    fn pgp_key(
        &self,
        fingerprint: mail_domain::Fingerprint,
    ) -> Result<Option<mail_domain::PgpKey>, StoreError> {
        Ok(self.inner.borrow().pgp_keys.get(&fingerprint).cloned())
    }

    fn pgp_keys_for(&self, address: &str) -> Result<Vec<mail_domain::PgpKey>, StoreError> {
        Ok(self.inner.borrow().pgp_keys_for(address))
    }

    fn pgp_keys_by_id(
        &self,
        id: mail_domain::KeyId,
    ) -> Result<Vec<mail_domain::PgpKey>, StoreError> {
        Ok(self.inner.borrow().pgp_keys_by_id(id))
    }

    fn put_pgp_key(&self, key: mail_domain::PgpKey) -> Result<mail_domain::PgpKey, StoreError> {
        Ok(self.inner.borrow_mut().put_pgp_key(key))
    }

    fn set_pgp_trust(
        &self,
        fingerprint: mail_domain::Fingerprint,
        trust: mail_domain::KeyTrust,
    ) -> Result<(), StoreError> {
        self.inner.borrow_mut().set_pgp_trust(fingerprint, trust)
    }

    fn delete_pgp_key(&self, fingerprint: mail_domain::Fingerprint) -> Result<bool, StoreError> {
        Ok(self
            .inner
            .borrow_mut()
            .pgp_keys
            .remove(&fingerprint)
            .is_some())
    }

    fn autocrypt_peer(
        &self,
        address: &str,
    ) -> Result<Option<mail_domain::AutocryptPeer>, StoreError> {
        Ok(self.inner.borrow().autocrypt_peer(address))
    }

    fn put_autocrypt_peer(&self, peer: &mail_domain::AutocryptPeer) -> Result<(), StoreError> {
        self.inner.borrow_mut().put_autocrypt_peer(peer);
        Ok(())
    }

    fn smime_certs(&self) -> Result<Vec<mail_domain::SmimeCert>, StoreError> {
        // By fingerprint, as the SQLite side sorts them.
        Ok(self.inner.borrow().smime_certs.values().cloned().collect())
    }

    fn smime_cert(
        &self,
        fingerprint: mail_domain::CertFingerprint,
    ) -> Result<Option<mail_domain::SmimeCert>, StoreError> {
        Ok(self.inner.borrow().smime_certs.get(&fingerprint).cloned())
    }

    fn smime_certs_for(&self, address: &str) -> Result<Vec<mail_domain::SmimeCert>, StoreError> {
        Ok(self.inner.borrow().smime_certs_for(address))
    }

    fn put_smime_cert(
        &self,
        cert: mail_domain::SmimeCert,
    ) -> Result<mail_domain::SmimeCert, StoreError> {
        Ok(self.inner.borrow_mut().put_smime_cert(cert))
    }

    fn set_smime_trust(
        &self,
        fingerprint: mail_domain::CertFingerprint,
        trust: mail_domain::KeyTrust,
    ) -> Result<(), StoreError> {
        self.inner.borrow_mut().set_smime_trust(fingerprint, trust)
    }

    fn delete_smime_cert(
        &self,
        fingerprint: mail_domain::CertFingerprint,
    ) -> Result<bool, StoreError> {
        Ok(self
            .inner
            .borrow_mut()
            .smime_certs
            .remove(&fingerprint)
            .is_some())
    }

    fn contacts_matching(&self, typed: &str, k: usize) -> Result<Vec<crate::Contact>, StoreError> {
        Ok(self.inner.borrow().contacts_like(typed, k))
    }

    fn contact(&self, address: &str) -> Result<Option<crate::Contact>, StoreError> {
        Ok(self.inner.borrow().one_contact(address))
    }

    fn contacts(&self) -> Result<Vec<crate::Contact>, StoreError> {
        Ok(self.inner.borrow().every_contact())
    }

    fn put_contact(
        &self,
        address: &str,
        name: Option<&str>,
        origin: &crate::Origin,
    ) -> Result<crate::Contact, StoreError> {
        self.inner.borrow_mut().give_contact(address, name, origin)
    }

    fn delete_contact(&self, address: &str) -> Result<bool, StoreError> {
        Ok(self.inner.borrow_mut().drop_contact(address))
    }

    fn vips(&self) -> Result<Vec<crate::Vip>, StoreError> {
        Ok(self.inner.borrow().every_vip())
    }

    fn put_vip(&self, address: &str, name: Option<&str>) -> Result<crate::Vip, StoreError> {
        self.inner.borrow_mut().mark_vip(address, name)
    }

    fn delete_vip(&self, address: &str) -> Result<bool, StoreError> {
        Ok(self.inner.borrow_mut().unmark_vip(address))
    }

    fn address_book(&self, url: &str) -> Result<Option<crate::AddressBook>, StoreError> {
        Ok(self.inner.borrow().read_book(url))
    }

    fn put_address_book(&self, book: &crate::AddressBook) -> Result<(), StoreError> {
        self.inner.borrow_mut().write_book(book);
        Ok(())
    }

    fn address_books(&self) -> Result<Vec<crate::AddressBook>, StoreError> {
        Ok(self.inner.borrow().books.values().cloned().collect())
    }

    fn groups(&self) -> Result<Vec<crate::Group>, StoreError> {
        Ok(self.inner.borrow().every_group())
    }

    fn group(&self, id: &crate::GroupId) -> Result<Option<crate::Group>, StoreError> {
        Ok(self.inner.borrow().one_group(id))
    }

    fn put_group(&self, group: &crate::Group) -> Result<(), StoreError> {
        self.inner.borrow_mut().write_group(group);
        Ok(())
    }

    fn delete_group(&self, id: &crate::GroupId) -> Result<bool, StoreError> {
        Ok(self.inner.borrow_mut().drop_group(id))
    }

    fn cards(&self) -> Result<Vec<crate::PersonCard>, StoreError> {
        Ok(self.inner.borrow().every_card())
    }

    fn card(&self, id: &crate::CardId) -> Result<Option<crate::PersonCard>, StoreError> {
        Ok(self.inner.borrow().one_card(id))
    }

    fn card_of(&self, address: &str) -> Result<Option<crate::PersonCard>, StoreError> {
        Ok(self.inner.borrow().card_listing(address))
    }

    fn put_card(&self, card: &crate::PersonCard) -> Result<(), StoreError> {
        self.inner.borrow_mut().write_card(card);
        Ok(())
    }

    fn delete_card(&self, id: &crate::CardId) -> Result<bool, StoreError> {
        Ok(self.inner.borrow_mut().drop_card(id))
    }
}

impl Inner {
    /// As `SqliteStore`'s marks: only a mailbox that has a cursor holds a time, as the columns
    /// live on its `sync_state` row.
    fn mark_swept(&mut self, mailbox: &MailboxRef, mark: impl FnOnce(&mut Swept)) {
        let key = (mailbox.account.clone(), mailbox.path.clone());
        if self.sync.contains_key(&key) {
            mark(self.swept.entry(key).or_default());
        }
    }

    /// One page, filtered only by [`Filter::fit`].
    fn threads(
        &self,
        query: &Query,
        now: DateTime<Utc>,
    ) -> Result<Page<ThreadSummary>, StoreError> {
        let property = query.sort.property;
        let mut keyed = Vec::new();
        for summary in self.matching(&query.filter, now) {
            let messages = self.messages_of(summary.id);
            keyed.push((sort_key(&summary, &messages, property)?, summary));
        }
        keyed.sort_by(|a, b| {
            let ord = a.0.cmp(&b.0);
            match query.sort.dir {
                SortDir::Asc => ord,
                SortDir::Desc => ord.reverse(),
            }
        });
        if let Some(cursor) = &query.page.after {
            let after = decode_cursor(cursor, property)?;
            keyed.retain(|(key, _)| match query.sort.dir {
                SortDir::Asc => *key > after,
                SortDir::Desc => *key < after,
            });
        }
        let limit = usize::try_from(query.page.limit).unwrap_or(usize::MAX);
        let more = keyed.len() > limit;
        keyed.truncate(limit);
        let next = if more {
            keyed.last().map(|(key, _)| encode_cursor(key))
        } else {
            None
        };
        Ok(Page {
            items: keyed.into_iter().map(|(_, summary)| summary).collect(),
            next,
        })
    }

    /// Threads whose summary [`Filter::fit`] accepts.
    ///
    /// `body_text` is every message body, oldest first, joined with newlines. Co-occurrence
    /// is defined on the whole thread, and [`MatchCtx`] has one body slot. A phrase can
    /// therefore sit across that join; FTS5 will not, because a phrase cannot cross rows.
    fn matching(&self, filter: &Filter, now: DateTime<Utc>) -> Vec<ThreadSummary> {
        let ids: Vec<ThreadId> = self.threads.keys().copied().collect();
        let vips: Vec<String> = self.vips.keys().cloned().collect();
        let mut out = Vec::new();
        for id in ids {
            let Some((summary, body)) = self.view(id) else {
                continue;
            };
            let messages = self.messages_of(id);
            let folders: Vec<mail_domain::Placed> =
                messages.iter().flat_map(|m| self.placed_of(m.id)).collect();
            let sizes: Vec<u64> = messages
                .iter()
                .map(|m| {
                    mail_domain::filter::message_size(m)
                        .max(self.server_sizes.get(&m.id).copied().unwrap_or(0))
                })
                .collect();
            let cc: Vec<mail_domain::Address> =
                messages.iter().flat_map(|m| m.cc.clone()).collect();
            let ctx = MatchCtx {
                summary: &summary,
                corpus: body.as_deref(),
                folders: &folders,
                sizes: &sizes,
                cc: &cc,
                vips: &vips,
                now,
            };
            if filter.fit(&ctx) {
                out.push(summary);
            }
        }
        out
    }

    fn view(&self, id: ThreadId) -> Option<(ThreadSummary, Option<String>)> {
        let (snooze, pin, mute, follow_up) = {
            let state = self.threads.get(&id)?;
            (state.snooze, state.pin, state.mute, state.follow_up)
        };
        let messages = self.messages_of(id);
        if messages.is_empty() {
            return None;
        }
        let body = thread_corpus(&messages);
        let summary = ThreadSummary::derive(id, &messages, snooze, pin, mute, follow_up);
        Some((summary, body))
    }

    /// Every mailbox one message has a server address in, with whether it is still filed there:
    /// what [`mail_domain::Filter::InFolder`] weighs, read from the same rows `remote_map`
    /// holds, the account's reported roles, and the queued `File` moves and `Copy` copies pending
    /// on it. Kept in step with `sqlite/placed.rs` and `sql::IN_FOLDER`, which the parity
    /// proptest holds it to.
    fn placed_of(&self, message: MessageId) -> Vec<mail_domain::Placed> {
        let Some(held) = self.messages.get(&message) else {
            return Vec::new();
        };
        let roles = self
            .caps
            .get(&held.account)
            .map(|caps| caps.folders.clone())
            .unwrap_or_default();
        self.placing_of(message).placed(held.mailbox, &roles)
    }

    /// Kept in step with `sqlite/placed.rs`, which the parity proptest holds it to.
    fn placing_of(&self, message: MessageId) -> mail_domain::Placing {
        let Some(held) = self.messages.get(&message) else {
            return mail_domain::Placing::default();
        };
        let queued = |wanted: fn(&ProtoOp) -> Option<&String>| -> Vec<String> {
            self.pending
                .iter()
                .filter(|row| row.message == message)
                .filter_map(|row| {
                    self.outbox
                        .get(&row.outbox)
                        .and_then(|o| wanted(&o.op))
                        .cloned()
                })
                .collect()
        };
        let moving = queued(|op| match op {
            ProtoOp::File { folder, .. } => Some(folder),
            _ => None,
        });
        let mut copying = queued(|op| match op {
            ProtoOp::Copy { folder, .. } => Some(folder),
            _ => None,
        });
        copying.sort_unstable();
        copying.dedup();
        let mut paths: Vec<&str> = self
            .remotes
            .iter()
            .filter(|row| row.message == message)
            .map(|row| row.mailbox.as_str())
            .collect();
        paths.sort_unstable();
        paths.dedup();
        let folder = |path: &str| MailboxRef {
            account: held.account.clone(),
            path: path.to_owned(),
        };
        mail_domain::Placing {
            addresses: paths.into_iter().map(folder).collect(),
            moving,
            copying: copying.iter().map(|path| folder(path)).collect(),
            unplaced: self.unplaced.contains_key(&(held.account.clone(), message)),
        }
    }

    fn summary_of(&self, id: ThreadId) -> Option<ThreadSummary> {
        self.view(id).map(|(summary, _)| summary)
    }

    /// Oldest first, ties broken by id, labels in id order. That is the order
    /// `ThreadSummary::derive` sees when SQLite reloads a thread.
    fn messages_of(&self, thread: ThreadId) -> Vec<Message> {
        let mut messages: Vec<Message> = self
            .messages
            .values()
            .filter(|m| m.thread == thread)
            .cloned()
            .collect();
        messages.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
        for message in &mut messages {
            message.labels.sort();
        }
        messages
    }

    fn write_change(&mut self, change: &Change) -> Result<(), StoreError> {
        match change {
            Change::MessageRead(id, state) => {
                if let Some(message) = self.messages.get_mut(id) {
                    message.read = *state;
                }
            }
            Change::MessageStar(id, star) => {
                if let Some(message) = self.messages.get_mut(id) {
                    message.star = *star;
                }
            }
            Change::MessageFlag(id, hue) => {
                if let Some(message) = self.messages.get_mut(id) {
                    message.flag = *hue;
                }
            }
            Change::MessageMailbox(id, role) => {
                if let Some(message) = self.messages.get_mut(id) {
                    message.mailbox = *role;
                }
            }
            Change::MessageLabel(id, label, membership) => {
                if let Some(message) = self.messages.get_mut(id) {
                    match membership {
                        Membership::In => {
                            if !message.labels.contains(label) {
                                message.labels.push(*label);
                            }
                        }
                        Membership::Out => message.labels.retain(|existing| existing != label),
                    }
                }
            }
            Change::ThreadSnooze(id, snooze) => {
                if let Some(thread) = self.threads.get_mut(id) {
                    thread.snooze = *snooze;
                }
            }
            Change::ThreadPin(id, pin) => {
                if let Some(thread) = self.threads.get_mut(id) {
                    thread.pin = *pin;
                }
            }
            Change::ThreadMute(id, mute) => {
                if let Some(thread) = self.threads.get_mut(id) {
                    thread.mute = *mute;
                }
            }
            Change::ThreadFollowUp(id, follow_up) => {
                if let Some(thread) = self.threads.get_mut(id) {
                    thread.follow_up = *follow_up;
                }
            }
            Change::MessageUpsert(message) => self.upsert_message(message)?,
            Change::MessageDelete(id) => {
                self.delete_message(*id);
            }
            Change::LabelUpsert(label) => {
                self.accounts.insert(label.account.clone());
                self.labels.insert(label.id, label.clone());
            }
            Change::DraftUpsert(draft) => {
                self.accounts.insert(draft.account.clone());
                self.drafts.insert(draft.id, (**draft).clone());
            }
            Change::DraftDelete(id) => {
                self.drafts.remove(id);
                // As the SQLite store does: a discarded draft's queued submission goes with it.
                self.outbox.retain(
                    |_, row| !matches!(&row.op, ProtoOp::Submit { draft, .. } if draft == id),
                );
            }
            Change::LabelRemove(id) => self.remove_label(*id),
            Change::FolderUpsert(folder) => self.upsert_folder(folder),
            Change::FolderRemove(mailbox) => self.remove_folder(mailbox),
            Change::FolderRename {
                from,
                to,
                delimiter,
            } => self.rename_folder(from, to, *delimiter),
        }
        Ok(())
    }

    fn upsert_message(&mut self, message: &Message) -> Result<(), StoreError> {
        if let Some(other) = self
            .by_key
            .get(&message.account)
            .and_then(|map| map.get(&message.key))
            && *other != message.id
        {
            return Err(StoreError::db(format!(
                "message key already maps to {other}"
            )));
        }
        let previous = self.messages.remove(&message.id);
        if let Some(prev) = &previous
            && let Some(map) = self.by_key.get_mut(&prev.account)
        {
            map.remove(&prev.key);
        }
        self.threads.entry(message.thread).or_insert(ThreadState {
            snooze: Snooze::Inactive,
            pin: Pin::Unpinned,
            mute: Mute::Unmuted,
            follow_up: FollowUp::Inactive,
        });
        self.by_key
            .entry(message.account.clone())
            .or_default()
            .insert(message.key.clone(), message.id);
        self.accounts.insert(message.account.clone());
        let old_thread = previous.map(|prev| prev.thread);
        self.messages.insert(message.id, message.clone());
        if let Some(old) = old_thread
            && old != message.thread
            && !self.has_messages(old)
        {
            self.threads.remove(&old);
        }
        Ok(())
    }

    fn delete_message(&mut self, id: MessageId) -> Option<ThreadId> {
        let prev = self.messages.remove(&id)?;
        if let Some(map) = self.by_key.get_mut(&prev.account) {
            map.remove(&prev.key);
        }
        self.remotes.retain(|row| row.message != id);
        self.server_sizes.remove(&id);
        self.unplaced.retain(|(_, message), _| *message != id);
        self.pending.retain(|row| row.message != id);
        self.receipts.remove(&id);
        self.invites.remove(&id);
        self.found.remove(&id);
        if !self.has_messages(prev.thread) {
            self.threads.remove(&prev.thread);
        }
        Some(prev.thread)
    }

    fn has_messages(&self, thread: ThreadId) -> bool {
        self.messages.values().any(|m| m.thread == thread)
    }

    fn thread_of(&self, id: MessageId) -> Option<ThreadId> {
        self.messages.get(&id).map(|m| m.thread)
    }

    /// Server truth, then still-pending local changes on the threads that moved.
    fn ingest(
        &mut self,
        account: AccountId,
        ingest: &Ingest,
        rows: &[mail_domain::Row],
        now: DateTime<Utc>,
    ) -> Result<crate::Ingested, StoreError> {
        self.accounts.insert(account.clone());
        let mut changes = Vec::new();
        let mut touched = BTreeSet::new();

        if ingest.validity == UidValidity::Reset {
            self.remotes
                .retain(|row| !(row.account == account && row.mailbox == ingest.mailbox.path));
            self.forget_destroyed_in(account.clone(), &ingest.mailbox.path);
        }

        for label in &ingest.labels {
            let change = Change::LabelUpsert(label.clone());
            self.write_change(&change)?;
            changes.push(change);
        }

        for fetched in &ingest.messages {
            let id = if let Some(id) = self.message_by_key(account.clone(), &fetched.key) {
                // A copy in the inbox, of a message first found in a folder.
                if let Some(role) = self.messages.get(&id).and_then(|held| {
                    crate::filing::after_arrival(held.mailbox, fetched.message.mailbox)
                }) {
                    let change = Change::MessageMailbox(id, role);
                    self.write_change(&change)?;
                    changes.push(change);
                }
                id
            } else {
                self.upsert_message(&fetched.message)?;
                changes.push(Change::MessageUpsert(Box::new(fetched.message.clone())));
                touched.insert(fetched.message.thread);
                fetched.message.id
            };
            self.map_remote(account.clone(), &fetched.remote, id);
            self.learn_fetched(account.clone(), id, &fetched.message);
            if let Some(thread) = self.thread_of(id) {
                touched.insert(thread);
            }
        }

        // What the messages taught about keys, once they are written; a lesson that cannot be
        // kept costs the mail nothing.
        let mut keys_changed = false;
        for row in rows {
            match self.write_row(row, now) {
                Ok(changed) => keys_changed |= changed,
                Err(why) => log::warn!("what a message taught about a key was not kept: {why}"),
            }
        }

        // Only what differs from what is held, as `SqliteStore` does: the flags of a whole
        // mailbox arrive every pass, and what has not changed has nothing to say.
        for (remote, read, star) in &ingest.flags {
            let Some(id) = self.message_by_remote(account.clone(), remote) else {
                continue;
            };
            let Some(held) = self.messages.get(&id) else {
                continue;
            };
            let mut differs = Vec::new();
            if held.read != *read {
                differs.push(Change::MessageRead(id, *read));
            }
            if held.star != *star {
                differs.push(Change::MessageStar(id, *star));
            }
            if differs.is_empty() {
                continue;
            }
            for change in differs {
                self.write_change(&change)?;
                changes.push(change);
            }
            if let Some(thread) = self.thread_of(id) {
                touched.insert(thread);
            }
        }

        for (remote, hue) in &ingest.flag_colors {
            let Some(id) = self.message_by_remote(account.clone(), remote) else {
                continue;
            };
            if self.messages.get(&id).is_none_or(|held| held.flag == *hue) {
                continue;
            }
            let change = Change::MessageFlag(id, *hue);
            self.write_change(&change)?;
            changes.push(change);
            if let Some(thread) = self.thread_of(id) {
                touched.insert(thread);
            }
        }

        for remote in &ingest.gone {
            self.forget_destroyed(account.clone(), remote);
            if let Some(id) = self.message_by_remote(account.clone(), remote) {
                self.remove_remote(account.clone(), remote);
                if !self.remotes.iter().any(|row| row.message == id) {
                    if let Some(thread) = self.thread_of(id) {
                        touched.insert(thread);
                    }
                    let change = Change::MessageDelete(id);
                    self.write_change(&change)?;
                    changes.push(change);
                } else if let Some(role) = self.after_leaving(account.clone(), id, remote) {
                    // Moved out of the inbox by another client, and still held elsewhere.
                    if let Some(thread) = self.thread_of(id) {
                        touched.insert(thread);
                    }
                    let change = Change::MessageMailbox(id, role);
                    self.write_change(&change)?;
                    changes.push(change);
                }
            }
        }

        // Pending rows are the local changes the server has not confirmed. They go back on
        // top of whatever the poll just wrote, or a star flips back on the next sync.
        let pending = self.pending_for_threads(&touched);
        for change in &pending {
            self.write_change(change)?;
            changes.push(change.clone());
        }

        // Only a survey moves the cursor. A header or body batch has `None` and must leave
        // whatever the last survey recorded alone — overwriting it is what destroyed every
        // IMAP account's UIDVALIDITY and HIGHESTMODSEQ on every pass.
        if let Some(cursor) = &ingest.cursor {
            let _previous = self
                .sync
                .insert((account, ingest.mailbox.path.clone()), cursor.clone());
        }

        Ok(crate::Ingested {
            patch: Patch {
                id: ChangeId::generate(),
                changes,
            },
            keys_changed,
        })
    }

    /// Mirrors `SqliteStore::write_refile`.
    fn refile(
        &mut self,
        account: AccountId,
        filed: &[(RemoteRef, mail_domain::MailboxRole)],
    ) -> Result<Patch, StoreError> {
        let mut changes = Vec::new();
        let mut touched = BTreeSet::new();
        for (remote, role) in filed {
            let Some(id) = self.message_by_remote(account.clone(), remote) else {
                continue;
            };
            if self.messages.get(&id).is_none_or(|m| m.mailbox == *role) {
                continue;
            }
            let change = Change::MessageMailbox(id, *role);
            self.write_change(&change)?;
            changes.push(change);
            if let Some(thread) = self.thread_of(id) {
                touched.insert(thread);
            }
        }
        for change in self.pending_for_threads(&touched) {
            self.write_change(&change)?;
            changes.push(change);
        }
        Ok(Patch {
            id: ChangeId::generate(),
            changes,
        })
    }

    /// Mirrors `SqliteStore::write_import`.
    fn import(
        &mut self,
        account: AccountId,
        import: &mail_domain::Import,
    ) -> Result<Patch, StoreError> {
        self.accounts.insert(account.clone());
        let mut changes = Vec::new();
        for kept in &import.messages {
            let id = if let Some(id) = self.message_by_key(account.clone(), &kept.key) {
                id
            } else {
                self.upsert_message(&kept.message)?;
                changes.push(Change::MessageUpsert(Box::new(kept.message.clone())));
                kept.message.id
            };
            self.learn_fetched(account.clone(), id, &kept.message);
            for name in &kept.labels {
                let label = self.label_named(account.clone(), name);
                let held = self
                    .messages
                    .get(&id)
                    .is_some_and(|message| message.labels.contains(&label));
                if held {
                    continue;
                }
                let change = Change::MessageLabel(id, label, Membership::In);
                self.write_change(&change)?;
                changes.push(change);
            }
        }
        Ok(Patch {
            id: ChangeId::generate(),
            changes,
        })
    }

    /// The label called `name` on `account`, made the user's own if it is new.
    fn label_named(&mut self, account: AccountId, name: &str) -> LabelId {
        if let Some(label) = self
            .labels
            .values()
            .find(|label| label.account == account && label.name == name)
        {
            return label.id;
        }
        let label = Label {
            id: LabelId::generate(),
            account,
            name: name.to_owned(),
            color: None,
            origin: mail_domain::LabelOrigin::User,
        };
        let id = label.id;
        self.labels.insert(id, label);
        id
    }

    /// [`crate::filing::after_leaving`], over what this store holds.
    fn after_leaving(
        &self,
        account: AccountId,
        id: MessageId,
        left: &RemoteRef,
    ) -> Option<mail_domain::MailboxRole> {
        let held = self.messages.get(&id)?.mailbox;
        let (left, ..) = remote_parts(left);
        let mut remaining: Vec<String> = Vec::new();
        for row in self.remotes.iter().filter(|row| row.message == id) {
            if !remaining.contains(&row.mailbox) {
                remaining.push(row.mailbox.clone());
            }
        }
        let roles = self
            .caps
            .get(&account)
            .map(|caps| caps.folders.clone())
            .unwrap_or_default();
        crate::filing::after_leaving(held, &left, &remaining, &roles)
    }

    fn message_by_key(&self, account: AccountId, key: &MessageKey) -> Option<MessageId> {
        self.by_key
            .get(&account)
            .and_then(|map| map.get(key))
            .copied()
    }

    fn message_by_remote(&self, account: AccountId, remote: &RemoteRef) -> Option<MessageId> {
        self.remotes
            .iter()
            .find(|row| same_remote(row, account.clone(), remote))
            .map(|row| row.message)
    }

    fn map_remote(&mut self, account: AccountId, remote: &RemoteRef, message: MessageId) {
        // Found again: as the `unplaced_found_*` triggers.
        self.unplaced.remove(&(account.clone(), message));
        if let Some(row) = self
            .remotes
            .iter_mut()
            .find(|row| same_remote(row, account.clone(), remote))
        {
            row.message = message;
            return;
        }
        let (mailbox, uidvalidity, uid, uidl) = remote_parts(remote);
        self.remotes.push(RemoteRow {
            account,
            mailbox,
            uidvalidity,
            uid,
            uidl,
            message,
        });
    }

    fn remove_remote(&mut self, account: AccountId, remote: &RemoteRef) {
        self.remotes
            .retain(|row| !same_remote(row, account.clone(), remote));
    }

    fn pending_for_threads(&self, threads: &BTreeSet<ThreadId>) -> Vec<Change> {
        let mut rows: Vec<&PendingRow> = self
            .pending
            .iter()
            .filter(|row| {
                self.messages
                    .get(&row.message)
                    .is_some_and(|message| threads.contains(&message.thread))
            })
            .collect();
        rows.sort_by_key(|row| (row.outbox, row.message));
        rows.into_iter()
            .flat_map(|row| row.changes.clone())
            .collect()
    }

    fn enqueue(
        &mut self,
        account: AccountId,
        intent: &RemoteIntent,
        undo: &Patch,
        forward: Option<mail_domain::UndoId>,
        now: DateTime<Utc>,
    ) -> Result<Option<OutboxId>, StoreError> {
        let Some(op) = self.resolve_intent(account.clone(), intent)? else {
            return Ok(None);
        };
        if !self.accounts.contains(&account) {
            return Err(StoreError::NoAccount(account));
        }
        let messages = crate::dispatch::addressed(intent, &|m: MessageId| {
            Ok(!self.refs_for(account.clone(), &[m])?.is_empty()
                || self.unplaced.contains_key(&(account.clone(), m)))
        })?;
        // As `SqliteStore::queue`: a draft's upload still waiting is stale, and goes; a new
        // upload takes over its backoff.
        let (mut attempts, mut next_attempt) = (0_u32, now);
        if let Some(draft) = crate::dispatch::draft_copy_of(intent) {
            let stale: Vec<OutboxId> = self
                .outbox
                .iter()
                .filter(|(_, row)| {
                    row.account == account
                        && matches!(&row.op, ProtoOp::KeepDraft { draft: queued, .. } if *queued == draft)
                })
                .map(|(id, _)| *id)
                .collect();
            for id in stale {
                if matches!(intent, RemoteIntent::KeepDraft { .. }) {
                    attempts = attempts.max(self.outbox[&id].attempts);
                    next_attempt = next_attempt.max(self.outbox[&id].next_attempt);
                }
                self.replaced.insert(id);
                self.drop_entry(id);
            }
        }
        let id = OutboxId::from_i64(self.next_outbox);
        self.next_outbox += 1;
        // As `SqliteStore::queue`: kept before the caller removes the messages.
        if let RemoteIntent::Destroy { messages } = intent {
            for message in messages {
                for remote in self.refs_for(account.clone(), &[*message])? {
                    self.keep_destroyed(account.clone(), *message, &remote, id);
                }
            }
        }
        self.outbox.insert(
            id,
            OutboxRow {
                account,
                op,
                messages,
                undo: undo.clone(),
                forward,
                attempts,
                next_attempt,
            },
        );
        for (message, changes) in crate::pending::pending_of(intent) {
            if changes.is_empty() {
                continue;
            }
            self.pending.push(PendingRow {
                message,
                outbox: id,
                changes,
            });
        }
        Ok(Some(id))
    }

    /// [`Store::commit`], without the undoing of a failure.
    fn commit(
        &mut self,
        commit: &mail_domain::Commit,
    ) -> Result<mail_domain::commit::Written, StoreError> {
        use mail_domain::{Expect, Resolve, Row, Unplaced};
        let mut queued: Vec<Option<OutboxId>> = vec![None; commit.queue.len()];
        for row in &commit.rows {
            if let Row::Expect(Expect::Draft {
                draft,
                updated,
                state,
            }) = row
                && !self
                    .drafts
                    .get(draft)
                    .is_some_and(|now| now.updated == *updated && now.state == *state)
            {
                return Err(StoreError::Stale);
            }
        }
        for when in [Resolve::BeforeForward, Resolve::AfterForward] {
            if when == Resolve::AfterForward {
                self.accounts.insert(commit.account.clone());
                for change in &commit.forward.changes {
                    self.write_change(change)?;
                }
            }
            for (at, queue) in commit.queue.iter().enumerate() {
                if queue.resolve != when {
                    continue;
                }
                let id = self.enqueue(
                    commit.account.clone(),
                    &queue.intent,
                    &queue.undo,
                    queue.id,
                    commit.at,
                )?;
                if id.is_none() && queue.unplaced == Unplaced::Rollback {
                    return Err(StoreError::NotQueued);
                }
                queued[at] = id;
            }
        }
        let mut keys_changed = false;
        for row in &commit.rows {
            keys_changed |= self.write_row(row, commit.at)?;
        }
        Ok(mail_domain::commit::Written {
            queued,
            keys_changed,
        })
    }

    /// One [`mail_domain::Row`], as `SqliteStore::write_row` writes it. Whether it changed the
    /// keys or certificates held.
    fn write_row(&mut self, row: &mail_domain::Row, at: DateTime<Utc>) -> Result<bool, StoreError> {
        use mail_domain::Row;
        match row {
            Row::JunkTaught {
                account,
                message,
                words,
                judged,
            } => {
                self.junk_learn(account.clone(), *message, words, *judged);
            }
            Row::JunkForgotten {
                message, judged, ..
            } => {
                self.junk_forget(*message, *judged);
            }
            Row::Withdrawn { forward, inverse } => {
                self.withdraw(*forward, inverse, at)?;
            }
            Row::SendState { draft, state, at } => {
                let draft = self
                    .drafts
                    .get_mut(draft)
                    .ok_or(StoreError::NoDraft(*draft))?;
                draft.state = state.clone();
                draft.updated = *at;
            }
            Row::FollowUpHeld {
                draft,
                account,
                message_id,
                thread,
                due,
                set,
            } => {
                self.follow_up_held.insert(
                    *draft,
                    crate::FollowUpHold {
                        draft: *draft,
                        account: account.clone(),
                        message_id: message_id.clone(),
                        thread: *thread,
                        at: *due,
                        set: *set,
                    },
                );
            }
            Row::FollowUpReleased { draft } => {
                self.follow_up_held.remove(draft);
            }
            Row::KeyLearned(taught) => {
                return crate::learned::learn(self, taught);
            }
            Row::Expect(_) => {}
        }
        Ok(false)
    }

    /// As `SqliteStore::withdraw_in`.
    fn withdraw(
        &mut self,
        forward: mail_domain::UndoId,
        inverse: &Patch,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let Some(id) = self
            .outbox
            .iter()
            .find(|(_, row)| {
                row.attempts == 0
                    && match row.forward {
                        Some(named) => named == forward,
                        None => &row.undo == inverse,
                    }
            })
            .map(|(id, _)| *id)
        else {
            return Ok(());
        };
        self.outbox_settle(
            id,
            Settle::Failed {
                reason: "taken back before it was sent".to_owned(),
                retry: Retry::Fatal("taken back".to_owned()),
            },
            now,
        )
    }

    /// As `SqliteStore::junk_learn`.
    fn junk_learn(
        &mut self,
        account: AccountId,
        message: MessageId,
        words: &[String],
        judged: mail_domain::Judged,
    ) {
        use mail_domain::Judged;
        let prior = self.junk_learned.get(&message).cloned();
        if prior.as_ref().is_some_and(|(_, said, _)| *said == judged) {
            return;
        }
        if let Some((_, said, taught)) = prior {
            self.junk_take_back(&account, &taught, said);
        }
        let totals = self.junk_totals.entry(account.clone()).or_default();
        match judged {
            Judged::Spam => totals.0 += 1,
            Judged::Ham => totals.1 += 1,
        }
        for word in words {
            let counts = self
                .junk_words
                .entry((account.clone(), word.clone()))
                .or_default();
            match judged {
                Judged::Spam => counts.0 += 1,
                Judged::Ham => counts.1 += 1,
            }
        }
        self.junk_learned
            .insert(message, (account, judged, words.to_vec()));
    }

    /// As `SqliteStore::junk_forget`.
    fn junk_forget(&mut self, message: MessageId, judged: mail_domain::Judged) {
        let Some((account, said, taught)) = self.junk_learned.get(&message).cloned() else {
            return;
        };
        if said != judged {
            return;
        }
        self.junk_take_back(&account, &taught, judged);
        self.junk_learned.remove(&message);
    }

    fn junk_take_back(
        &mut self,
        account: &AccountId,
        words: &[String],
        judged: mail_domain::Judged,
    ) {
        use mail_domain::Judged;
        let down = |n: &mut u64| *n = n.saturating_sub(1);
        if let Some(totals) = self.junk_totals.get_mut(account) {
            match judged {
                Judged::Spam => down(&mut totals.0),
                Judged::Ham => down(&mut totals.1),
            }
        }
        for word in words {
            if let Some(counts) = self.junk_words.get_mut(&(account.clone(), word.clone())) {
                match judged {
                    Judged::Spam => down(&mut counts.0),
                    Judged::Ham => down(&mut counts.1),
                }
            }
        }
    }

    fn resolve_intent(
        &self,
        account: AccountId,
        intent: &RemoteIntent,
    ) -> Result<Option<ProtoOp>, StoreError> {
        // Mirrors SqliteStore::resolve_intent: a submission addresses no existing message.
        if let Some(op) = crate::dispatch::unaddressed(intent) {
            return Ok(Some(op));
        }
        let messages = match intent {
            RemoteIntent::SetFlags { messages, .. }
            | RemoteIntent::SetFlag { messages, .. }
            | RemoteIntent::SetMailbox { messages, .. }
            | RemoteIntent::SetLabels { messages, .. }
            | RemoteIntent::File { messages, .. }
            | RemoteIntent::Copy { messages, .. }
            | RemoteIntent::AddKeyword { messages, .. }
            | RemoteIntent::Destroy { messages } => messages,
            RemoteIntent::Send { .. }
            | RemoteIntent::Folder(_)
            | RemoteIntent::Append { .. }
            | RemoteIntent::KeepDraft { .. }
            | RemoteIntent::DropDraft { .. } => unreachable!("handled above"),
        };
        let remotes = self.refs_for(account.clone(), messages)?;
        if remotes.is_empty()
            && !messages
                .iter()
                .any(|m| self.unplaced.contains_key(&(account.clone(), *m)))
        {
            return Ok(None);
        }
        Ok(Some(match intent {
            RemoteIntent::SetFlags { read, star, .. } => ProtoOp::SetFlags {
                remotes,
                read: *read,
                star: *star,
            },
            RemoteIntent::SetFlag { hue, .. } => ProtoOp::SetFlag { remotes, hue: *hue },
            RemoteIntent::SetMailbox { role, .. } => ProtoOp::SetMailbox {
                remotes,
                role: *role,
            },
            RemoteIntent::SetLabels { add, remove, .. } => ProtoOp::SetLabels {
                remotes,
                add: self.label_names(add),
                remove: self.label_names(remove),
            },
            RemoteIntent::AddKeyword { keyword, .. } => ProtoOp::AddKeyword {
                remotes,
                keyword: *keyword,
            },
            // The label's name is the folder's path. A label deleted since the op was queued
            // leaves nothing to file into, and nothing is sent.
            RemoteIntent::File { label, .. } => {
                match self.label_names(std::slice::from_ref(label)).pop() {
                    Some(folder) => ProtoOp::File { remotes, folder },
                    None => return Ok(None),
                }
            }
            // As filing: the label's name is the folder's path.
            RemoteIntent::Copy { label, .. } => {
                match self.label_names(std::slice::from_ref(label)).pop() {
                    Some(folder) => ProtoOp::Copy { remotes, folder },
                    None => return Ok(None),
                }
            }
            RemoteIntent::Destroy { .. } => ProtoOp::Destroy { remotes },
            RemoteIntent::Send { .. }
            | RemoteIntent::Folder(_)
            | RemoteIntent::Append { .. }
            | RemoteIntent::KeepDraft { .. }
            | RemoteIntent::DropDraft { .. } => unreachable!("handled above"),
        }))
    }

    fn refs_for(
        &self,
        account: AccountId,
        messages: &[MessageId],
    ) -> Result<Vec<RemoteRef>, StoreError> {
        let mut out = Vec::new();
        for id in messages {
            for row in &self.remotes {
                if row.account == account && row.message == *id {
                    out.push(row_to_remote(row)?);
                }
            }
        }
        Ok(out)
    }

    fn label_names(&self, labels: &[LabelId]) -> Vec<String> {
        labels
            .iter()
            .filter_map(|id| self.labels.get(id).map(|label| label.name.clone()))
            .collect()
    }

    /// Where `message` is on the server now.
    fn addresses_now(
        &self,
        account: AccountId,
        message: MessageId,
    ) -> Result<crate::dispatch::Place, StoreError> {
        use crate::dispatch::Place;
        if !self.messages.contains_key(&message) {
            // As `SqliteStore::addresses_now`: destroyed here, and still there until answered.
            let kept = self.destroyed_of(account, message)?;
            return Ok(if kept.is_empty() {
                Place::Gone
            } else {
                Place::At(kept)
            });
        }
        let found = self.refs_for(account.clone(), &[message])?;
        if found.is_empty()
            && let Some(unplaced) = self.unplaced.get(&(account, message))
        {
            return Ok(Place::Unplaced(unplaced.clone()));
        }
        Ok(Place::At(found))
    }

    fn outbox_due(
        &self,
        account: AccountId,
        now: DateTime<Utc>,
    ) -> Result<Vec<OutboxEntry>, StoreError> {
        let lookup = |m: MessageId| self.addresses_now(account.clone(), m);
        let mut out = Vec::new();
        for (id, row) in &self.outbox {
            if row.account != account || row.next_attempt > now {
                continue;
            }
            // As `sqlite::outbox`: where it would go now, or as queued if it would wait.
            let op = match crate::dispatch::own(row.op.clone(), &row.messages, &lookup)? {
                Dispatch::Send(op) => op,
                Dispatch::Wait | Dispatch::Moot | Dispatch::Lost(_) => row.op.clone(),
            };
            out.push(OutboxEntry {
                id: *id,
                account: row.account.clone(),
                op,
                undo: row.undo.clone(),
                forward: row.forward,
                attempts: row.attempts,
                next_attempt: row.next_attempt,
            });
        }
        Ok(out)
    }

    fn outbox_dispatch(&self, id: OutboxId) -> Result<Dispatch, StoreError> {
        let Some(row) = self.outbox.get(&id) else {
            return Ok(Dispatch::Wait);
        };
        let earlier: Vec<Vec<MessageId>> = self
            .outbox
            .range(..id)
            .filter(|(_, before)| before.account == row.account && !before.messages.is_empty())
            .map(|(_, before)| before.messages.clone())
            .collect();
        let account = row.account.clone();
        let lookup = |m: MessageId| self.addresses_now(account.clone(), m);
        crate::dispatch::in_queue(&earlier, row.op.clone(), &row.messages, &lookup)
    }

    fn outbox_settle(
        &mut self,
        id: OutboxId,
        settle: Settle,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        // As `SqliteStore::settle`: a draft's upload replaced while it ran has no row to settle,
        // and no other row is gone.
        if !self.outbox.contains_key(&id) {
            return if self.replaced.contains(&id) {
                Ok(())
            } else {
                Err(StoreError::db(format!("no such outbox entry: {id}")))
            };
        }
        match settle {
            Settle::Ok => {
                self.settle_destroyed(id, crate::dispatch::Answered::Done);
                // As the SQLite store does: a deleted mailbox is let go of once confirmed.
                let account = self.outbox[&id].account.clone();
                match self.outbox[&id].op.clone() {
                    ProtoOp::Folder(mail_domain::FolderWork::Delete { path, .. }) => {
                        self.forget_mailbox(account, &path);
                    }
                    ProtoOp::Submit {
                        draft,
                        mail_from,
                        rcpt_to,
                        ..
                    } => self.learn_submission(account, draft, &mail_from, &rcpt_to, now),
                    _ => {}
                }
                self.drop_entry(id)
            }
            Settle::Failed { reason: _, retry } => match &retry {
                Retry::Now | Retry::After(_) => {
                    let attempts = self.outbox[&id].attempts;
                    let floor = match &retry {
                        Retry::After(delay) => {
                            TimeDelta::from_std(*delay).unwrap_or(TimeDelta::zero())
                        }
                        _ => TimeDelta::zero(),
                    };
                    // `attempts` is the count before this failure, matching `sqlite::outbox`.
                    let wait = backoff(attempts).max(floor);
                    let when = now.checked_add_signed(wait).ok_or_else(|| {
                        StoreError::db("next_attempt overflowed DateTime".to_owned())
                    })?;
                    let row = self
                        .outbox
                        .get_mut(&id)
                        .ok_or_else(|| StoreError::db(format!("no such outbox entry: {id}")))?;
                    row.attempts = attempts.saturating_add(1);
                    row.next_attempt = when;
                }
                Retry::NeedsReauth | Retry::NeedsGrant => {
                    let when = now.checked_add_signed(reauth_delay()).ok_or_else(|| {
                        StoreError::db("next_attempt overflowed DateTime".to_owned())
                    })?;
                    self.outbox
                        .get_mut(&id)
                        .ok_or_else(|| StoreError::db(format!("no such outbox entry: {id}")))?
                        .next_attempt = when;
                }
                Retry::Fatal(_) => {
                    self.settle_destroyed(id, crate::dispatch::Answered::Refused);
                    let undo = self.outbox[&id].undo.clone();
                    self.drop_entry(id);
                    for change in &undo.changes {
                        self.write_change(change)?;
                    }
                }
            },
            Settle::InPart { done } => {
                self.settle_destroyed(id, crate::dispatch::Answered::Refused);
                let undo = self.outbox[&id].undo.clone();
                self.drop_entry(id);
                for change in crate::undo_rest(&undo, &done) {
                    self.write_change(change)?;
                }
            }
        }
        Ok(())
    }

    fn drop_entry(&mut self, id: OutboxId) {
        self.pending.retain(|row| row.outbox != id);
        self.outbox.remove(&id);
    }
}

/// Plain text of every message that has one, oldest first.
///
/// Kept in step with `thread_body` in `tests/store/parity.rs`. A newline is only a separator:
/// it adds no token, and it does not stop two tokens from being adjacent.
/// The full searchable text of a thread, as `messages_fts` indexes it.
///
/// Every message's subject, sender, `To`, `Cc` and body — not only the newest, and not only the
/// body. `ThreadSummary` carries the OLDEST message's subject and the NEWEST message's
/// sender, so a word appearing only in a reply's subject is findable in SQL and invisible to
/// `Filter::fit` unless it arrives through here. The parity proptest found exactly that.
fn thread_corpus(messages: &[Message]) -> Option<String> {
    let mut out = String::new();
    for message in messages {
        // The same fields, in the same order, as `sql::message_index`.
        let mut pieces = vec![
            Some(message.subject.as_str()),
            message.from.name.as_deref(),
            Some(message.from.email.as_str()),
        ];
        for addr in message.to.iter().chain(&message.cc) {
            pieces.push(addr.name.as_deref());
            pieces.push(Some(addr.email.as_str()));
        }
        pieces.push(message.body.text());
        for attachment in &message.attachments {
            pieces.push(Some(attachment.name.as_str()));
        }
        for piece in pieces.into_iter().flatten() {
            if piece.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(piece);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Fixed nine-digit nanoseconds, the same text `sqlite::row::from_time` stores.
fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

/// Where a thread stands in a sort: its value for the sort, then its date and its id, the
/// tie-breaks `sqlite::order_columns` orders by.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SortKey {
    value: SortValue,
    date: String,
    thread: String,
}

/// A sort's own value, as the SQLite column holds it: text, or a number that compares as one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum SortValue {
    Int(i64),
    Text(String),
}

impl SortValue {
    fn text(&self) -> String {
        match self {
            SortValue::Int(n) => n.to_string(),
            SortValue::Text(text) => text.clone(),
        }
    }
}

fn sort_key(
    summary: &ThreadSummary,
    messages: &[Message],
    property: Property,
) -> Result<SortKey, StoreError> {
    // A listed thread has a message, so it has facts; one with none would sort as empty, first.
    let (subject, sender, size) = match mail_domain::SortFacts::of(messages) {
        Some(facts) => (facts.subject, facts.sender, facts.size),
        None => (String::new(), String::new(), 0),
    };
    let value = match property {
        Property::Date => SortValue::Text(timestamp(summary.last_date)),
        Property::Subject => SortValue::Text(subject),
        Property::From | Property::Sender => SortValue::Text(sender),
        Property::Size => SortValue::Int(i64::try_from(size).unwrap_or(i64::MAX)),
        Property::Attachments => SortValue::Text(json_text("Attachments", &summary.attachments)?),
        Property::Pin => SortValue::Text(json_text("Pin", &summary.pin)?),
        Property::Unread => SortValue::Int(i64::from(summary.read == ReadState::Unread)),
        Property::Starred => SortValue::Int(i64::from(summary.star == Star::Starred)),
    };
    Ok(SortKey {
        value,
        date: timestamp(summary.last_date),
        thread: summary.id.to_string(),
    })
}

fn json_text<T: Serialize>(what: &str, value: &T) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(|e| StoreError::Decode {
        what: what.to_owned(),
        why: e.to_string(),
    })
}

fn encode_cursor(key: &SortKey) -> Cursor {
    Cursor(format!(
        "{}\u{1f}{}\u{1f}{}",
        key.value.text(),
        key.date,
        key.thread
    ))
}

/// Split from the right: the date and the id never hold the separator, and only the value is
/// free text.
fn decode_cursor(cursor: &Cursor, property: Property) -> Result<SortKey, StoreError> {
    let mut parts = cursor.0.rsplitn(3, '\u{1f}');
    let (Some(thread), Some(date), Some(value)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(StoreError::BadCursor);
    };
    let value = match property {
        Property::Size | Property::Unread | Property::Starred => {
            SortValue::Int(value.parse().map_err(|_| StoreError::BadCursor)?)
        }
        _ => SortValue::Text(value.to_owned()),
    };
    Ok(SortKey {
        value,
        date: date.to_owned(),
        thread: thread.to_owned(),
    })
}

fn remote_parts(remote: &RemoteRef) -> crate::remote_row::Columns {
    crate::remote_row::columns(remote)
}

fn same_remote(row: &RemoteRow, account: AccountId, remote: &RemoteRef) -> bool {
    if row.account != account {
        return false;
    }
    let (mailbox, uidvalidity, uid, uidl) = remote_parts(remote);
    row.mailbox == mailbox && row.uidvalidity == uidvalidity && row.uid == uid && row.uidl == uidl
}

fn row_to_remote(row: &RemoteRow) -> Result<RemoteRef, StoreError> {
    crate::remote_row::remote((
        row.mailbox.clone(),
        row.uidvalidity,
        row.uid,
        row.uidl.clone(),
    ))
}

/// 1s, 2s, 4s … capped at an hour. `attempts` is the count already recorded.
fn backoff(attempts: u32) -> TimeDelta {
    let secs = 1i64 << attempts.min(12);
    TimeDelta::try_seconds(secs.min(3600)).unwrap_or(TimeDelta::zero())
}

fn reauth_delay() -> TimeDelta {
    TimeDelta::try_hours(24)
        .unwrap_or_else(|| TimeDelta::try_seconds(24 * 3600).unwrap_or(TimeDelta::zero()))
}

impl crate::learned::Held for Inner {
    fn autocrypt_peer(
        &mut self,
        address: &str,
    ) -> Result<Option<mail_domain::AutocryptPeer>, StoreError> {
        Ok(Inner::autocrypt_peer(self, address))
    }

    fn put_autocrypt_peer(&mut self, peer: &mail_domain::AutocryptPeer) -> Result<(), StoreError> {
        Inner::put_autocrypt_peer(self, peer);
        Ok(())
    }

    fn pgp_key(
        &mut self,
        fingerprint: mail_domain::Fingerprint,
    ) -> Result<Option<mail_domain::PgpKey>, StoreError> {
        Ok(self.pgp_keys.get(&fingerprint).cloned())
    }

    fn put_pgp_key(&mut self, key: mail_domain::PgpKey) -> Result<mail_domain::PgpKey, StoreError> {
        Ok(Inner::put_pgp_key(self, key))
    }

    fn smime_cert(
        &mut self,
        fingerprint: mail_domain::CertFingerprint,
    ) -> Result<Option<mail_domain::SmimeCert>, StoreError> {
        Ok(self.smime_certs.get(&fingerprint).cloned())
    }

    fn put_smime_cert(
        &mut self,
        cert: mail_domain::SmimeCert,
    ) -> Result<mail_domain::SmimeCert, StoreError> {
        Ok(Inner::put_smime_cert(self, cert))
    }
}
