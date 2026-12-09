//! Writing: local patches, and server truth.
//!
//! The two are deliberately different operations. A [`Patch`] is small, invertible and
//! optimistic; an [`Ingest`] is bulk, not invertible, and *is* the truth. What joins them is
//! the reconciliation rule in [`SqliteStore::write_ingest`].

use super::SqliteStore;
use super::read::Recipients;
use super::row::{from_time, json, sender_columns, to_json, uuid};
use crate::changes::Topics;
use crate::{Ingested, StoreError};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    AccountCaps, Body, Change, FolderRoles, Import, Ingest, LabelOrigin, MailboxRole, Membership,
    Message, MessageId, Patch, RemoteRef, RfcMessageId, Row, ThreadId, ThreadSummary, UidValidity,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::BTreeSet;

/// A time as SQLite's own `datetime('now')` writes it, which is what `sync_state.synced_at` and
/// the blobs' times are, and what [`SqliteStore::last_synced`] reads.
fn sqlite_time(at: Timestamp) -> String {
    at.strftime("%Y-%m-%d %H:%M:%S").to_string()
}

/// A message joining a label. Written both when a message arrives and when a label is added.
const ADD_LABEL: &str = "INSERT OR IGNORE INTO message_labels (message, label) VALUES (?1, ?2)";

/// A `RemoteRef` flattened into the four columns `remote_map` is keyed by.
fn remote_key(
    account: AccountId,
    r: &RemoteRef,
) -> (String, String, Option<i64>, Option<i64>, Option<String>) {
    let (mailbox, uidvalidity, uid, uidl) = crate::remote_row::columns(r);
    (account.to_string(), mailbox, uidvalidity, uid, uidl)
}

/// How many entries of an [`Ingest`] one transaction writes: messages, flags, label lists and
/// removals, counted alike.
///
/// A few hundred, the size of the fetch batches the scale tests time in milliseconds, so a
/// write queued behind an ingest waits that long and not for the mailbox.
pub(crate) const INGEST_CHUNK: usize = 200;

/// `ingest` as a run of ingests of at most `size` entries, each written in its own transaction.
///
/// The entries keep their order — messages, then flags, then label lists, then removals — so a
/// flag still lands after the message it sits on, and a removal after the arrival it removes.
/// What may be split is what the batch was already made of: every entry is about one message,
/// and writing one is idempotent (a message is found by its key, an address is an upsert, the
/// address book counts a message once), so a crash between chunks leaves mail that the next pass
/// writes again rather than mail half-written. Each chunk refreshes the summaries and re-layers
/// the pending changes of the threads it touched before it commits, so a reader between chunks
/// sees whole threads with the user's changes on top, as it would between two ingests.
///
/// What is about the mailbox rather than a message goes where it has to:
/// - the `UIDVALIDITY` reset and the label definitions in the first chunk, before anything that
///   is addressed by a uid or names a label;
/// - the cursor in the last, so the place the next pass resumes from is never ahead of what is
///   stored. A pass that stops halfway resumes from the old cursor and refetches the rest.
fn chunks(ingest: Ingest, size: usize) -> Vec<Ingest> {
    let Ingest {
        mailbox,
        validity,
        cursor,
        messages,
        flags,
        labels,
        label_names,
        flag_colors,
        provider_threads,
        gone,
    } = ingest;
    let size = size.max(1);
    let entries = messages.len()
        + flags.len()
        + label_names.len()
        + flag_colors.len()
        + provider_threads.len()
        + gone.len();
    let count = entries.div_ceil(size).max(1);
    let mut out: Vec<Ingest> = (0..count)
        .map(|_| Ingest {
            mailbox: mailbox.clone(),
            validity: UidValidity::Same,
            cursor: None,
            messages: Vec::new(),
            flags: Vec::new(),
            labels: Vec::new(),
            label_names: Vec::new(),
            flag_colors: Vec::new(),
            provider_threads: Vec::new(),
            gone: Vec::new(),
        })
        .collect();
    // The n-th entry of the batch, across all four lists in order, goes in chunk n / size.
    let mut n = 0;
    let mut next = || {
        let at = n / size;
        n += 1;
        at
    };
    for message in messages {
        out[next()].messages.push(message);
    }
    for flag in flags {
        out[next()].flags.push(flag);
    }
    for named in label_names {
        out[next()].label_names.push(named);
    }
    for colour in flag_colors {
        out[next()].flag_colors.push(colour);
    }
    for thread in provider_threads {
        out[next()].provider_threads.push(thread);
    }
    for remote in gone {
        out[next()].gone.push(remote);
    }
    out[0].validity = validity;
    out[0].labels = labels;
    out[count - 1].cursor = cursor;
    out
}

/// What one change touches, for whoever reads again after it.
fn touched_by(change: &Change) -> Topics {
    match change {
        Change::MessageRead(..)
        | Change::MessageStar(..)
        | Change::MessageFlag(..)
        | Change::MessageMailbox(..)
        | Change::MessageUpsert(_)
        | Change::MessageDelete(_)
        | Change::ThreadSnooze(..)
        | Change::ThreadPin(..)
        | Change::ThreadMute(..) => Topics::SUMMARIES,
        Change::ThreadFollowUp(..) => Topics::SUMMARIES | Topics::FOLLOW_UPS,
        Change::MessageLabel(..) | Change::LabelRemove(_) => Topics::SUMMARIES | Topics::LABELS,
        Change::LabelUpsert(_) => Topics::LABELS,
        Change::DraftUpsert(_) | Change::DraftDelete(_) => Topics::DRAFTS | Topics::OUTBOX,
        Change::FolderUpsert(_) | Change::FolderRemove(_) => Topics::FOLDERS,
        // Every table that names a mailbox, and the server's labels named the same.
        Change::FolderRename { .. } => Topics::FOLDERS | Topics::LABELS | Topics::SUMMARIES,
    }
}

impl SqliteStore {
    /// Apply one domain change. Does not recompute summaries; the caller batches that.
    pub(super) fn write_change(
        &self,
        change: &Change,
        now: Timestamp,
    ) -> Result<Option<ThreadId>, StoreError> {
        // Held for the change, so what it touches is said with the commit of the write it is
        // part of: a patch of drafts says drafts, and one of stars says summaries.
        let _writer = self.touch(touched_by(change));
        let thread = match change {
            Change::MessageRead(id, state) => {
                self.connection()
                    .prepare_cached("UPDATE messages SET read = ?2 WHERE id = ?1")?
                    .execute(params![id.to_string(), to_json("ReadState", state)?])?;
                self.thread_of(*id)?
            }
            Change::MessageStar(id, star) => {
                self.connection()
                    .prepare_cached("UPDATE messages SET star = ?2 WHERE id = ?1")?
                    .execute(params![id.to_string(), to_json("Star", star)?])?;
                self.thread_of(*id)?
            }
            Change::MessageFlag(id, hue) => {
                self.connection()
                    .prepare_cached("UPDATE messages SET flag = ?2 WHERE id = ?1")?
                    .execute(params![id.to_string(), to_json("Hue", hue)?])?;
                self.thread_of(*id)?
            }
            Change::MessageMailbox(id, role) => {
                self.connection()
                    .prepare_cached("UPDATE messages SET mailbox = ?2 WHERE id = ?1")?
                    .execute(params![id.to_string(), to_json("MailboxRole", role)?])?;
                self.thread_of(*id)?
            }
            Change::MessageLabel(id, label, membership) => {
                match membership {
                    Membership::In => {
                        self.connection()
                            .prepare_cached(ADD_LABEL)?
                            .execute(params![id.to_string(), label.to_string()])?;
                    }
                    Membership::Out => {
                        self.connection()
                            .prepare_cached(
                                "DELETE FROM message_labels WHERE message = ?1 AND label = ?2",
                            )?
                            .execute(params![id.to_string(), label.to_string()])?;
                    }
                }
                self.thread_of(*id)?
            }
            Change::ThreadSnooze(id, snooze) => {
                self.connection()
                    .prepare_cached("UPDATE threads SET snooze = ?2 WHERE id = ?1")?
                    .execute(params![id.to_string(), to_json("Snooze", snooze)?])?;
                Some(*id)
            }
            Change::ThreadPin(id, pin) => {
                self.connection()
                    .prepare_cached("UPDATE threads SET pin = ?2 WHERE id = ?1")?
                    .execute(params![id.to_string(), to_json("Pin", pin)?])?;
                Some(*id)
            }
            Change::ThreadMute(id, mute) => {
                self.connection()
                    .prepare_cached("UPDATE threads SET mute = ?2 WHERE id = ?1")?
                    .execute(params![id.to_string(), to_json("Mute", mute)?])?;
                Some(*id)
            }
            Change::ThreadFollowUp(id, follow_up) => {
                self.connection()
                    .prepare_cached("UPDATE threads SET follow_up = ?2 WHERE id = ?1")?
                    .execute(params![id.to_string(), to_json("FollowUp", follow_up)?])?;
                Some(*id)
            }
            Change::MessageUpsert(msg) => {
                self.upsert_message(msg, now)?;
                Some(msg.thread)
            }
            Change::MessageDelete(id) => self.delete_message(*id)?,
            Change::LabelUpsert(label) => {
                self.write_label(label)?;
                None
            }
            // A draft belongs to no thread, so there is no summary to refresh: `None`
            // here means "nothing to recompute", not "nothing was written".
            Change::DraftUpsert(draft) => {
                self.write_draft(draft)?;
                None
            }
            Change::DraftDelete(id) => {
                self.delete_draft(*id)?;
                None
            }
            // Folders belong to no thread either. A label removal rebuilds the threads it
            // touched itself, because it can touch more than one.
            Change::LabelRemove(id) => {
                self.remove_label(*id)?;
                None
            }
            Change::FolderUpsert(folder) => {
                self.upsert_folder(folder)?;
                None
            }
            Change::FolderRemove(mailbox) => {
                self.remove_folder(mailbox)?;
                None
            }
            Change::FolderRename {
                from,
                to,
                delimiter,
            } => {
                self.rename_folder(from, to, *delimiter)?;
                None
            }
        };
        Ok(thread)
    }

    /// Remove a message, and say which thread it was in.
    pub(super) fn delete_message(&self, id: MessageId) -> Result<Option<ThreadId>, StoreError> {
        let _writer = self.touch(Topics::SUMMARIES);
        let thread = self.thread_of(id)?;
        self.connection()
            .prepare_cached("DELETE FROM messages WHERE id = ?1")?
            .execute(params![id.to_string()])?;
        Ok(thread)
    }

    /// Write a label, new or changed.
    pub(super) fn write_label(&self, label: &mail_domain::Label) -> Result<(), StoreError> {
        let _writer = self.touch(Topics::LABELS);
        self.connection()
            .prepare_cached(
                "INSERT INTO labels (id, account, name, color, origin) VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name, color=excluded.color,
                                               origin=excluded.origin",
            )?
            .execute(params![
                label.id.to_string(),
                label.account.to_string(),
                label.name,
                label
                    .color
                    .as_ref()
                    .map(|hue| to_json("Hue", hue))
                    .transpose()?,
                to_json("LabelOrigin", &label.origin)?,
            ])?;
        Ok(())
    }

    /// Where `message` is filed, if it is held.
    fn role_of(&self, message: MessageId) -> Result<Option<MailboxRole>, StoreError> {
        let found: Option<String> = self
            .reader()
            .prepare_cached("SELECT mailbox FROM messages WHERE id = ?1")?
            .query_row(params![message.to_string()], |r| r.get(0))
            .optional()?;
        found.map(|text| json("MailboxRole", &text)).transpose()
    }

    /// Every mailbox `message` still has a server address in.
    fn mailboxes_of(&self, message: MessageId) -> Result<Vec<String>, StoreError> {
        let db = self.reader();
        let mut stmt =
            db.prepare_cached("SELECT DISTINCT mailbox FROM remote_map WHERE message = ?1")?;
        let rows = stmt.query_map(params![message.to_string()], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The folder roles the account's server last reported, or none before it has reported any.
    pub(super) fn folder_roles(&self, account: AccountId) -> Result<FolderRoles, StoreError> {
        let stored: Option<String> = self
            .reader()
            .prepare_cached("SELECT caps FROM account_caps WHERE account = ?1")?
            .query_row(params![account.to_string()], |r| r.get(0))
            .optional()?;
        Ok(match stored {
            Some(text) => json::<AccountCaps>("AccountCaps", &text)?.folders,
            None => FolderRoles::default(),
        })
    }

    fn thread_of(&self, message: MessageId) -> Result<Option<ThreadId>, StoreError> {
        let found: Option<String> = self
            .reader()
            .prepare_cached("SELECT thread FROM messages WHERE id = ?1")?
            .query_row(params![message.to_string()], |r| r.get(0))
            .optional()?;
        found
            .map(|t| uuid("ThreadId", &t).map(ThreadId::from_uuid))
            .transpose()
    }

    /// Store `m`; a message first stored here is stamped `now`.
    pub(super) fn upsert_message(&self, m: &Message, now: Timestamp) -> Result<(), StoreError> {
        self.connection()
            .prepare_cached(
                "INSERT OR IGNORE INTO threads (id, account, snooze, pin)
                 VALUES (?1, ?2, '{\"kind\":\"inactive\"}', '{\"kind\":\"unpinned\"}')",
            )?
            .execute(params![m.thread.to_string(), m.account.to_string()])?;
        let recipients = Recipients {
            reply_to: m.reply_to.clone(),
            to: m.to.clone(),
            cc: m.cc.clone(),
            bcc: m.bcc.clone(),
        };
        let (from_name, from_email) = sender_columns(m.from.as_ref());
        self.connection()
            .prepare_cached(
                "INSERT INTO messages (id, thread, account, msg_key, date, from_name, from_email,
                     recipients, subject, in_reply_to, refs, rfc_message_id, read, star, mailbox,
                     body_text, body_raw, attachments, fts_text, stored_at, flag, size)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)
                 ON CONFLICT(id) DO UPDATE SET
                     thread=excluded.thread, subject=excluded.subject, from_name=excluded.from_name,
                     from_email=excluded.from_email, read=excluded.read,
                     star=excluded.star, flag=excluded.flag, mailbox=excluded.mailbox,
                     body_text=excluded.body_text,
                     attachments=excluded.attachments, recipients=excluded.recipients,
                     fts_text=excluded.fts_text,
                     size=max(excluded.size, messages.server_size)",
            )?
            .execute(params![
                m.id.to_string(),
                m.thread.to_string(),
                m.account.to_string(),
                to_json("MessageKey", &m.key)?,
                from_time(m.date),
                from_name,
                from_email,
                to_json("Recipients", &recipients)?,
                m.subject,
                m.in_reply_to.as_ref().map(RfcMessageId::as_str),
                to_json("references", &m.references)?,
                m.rfc_message_id.as_ref().map(RfcMessageId::as_str),
                to_json("ReadState", &m.read)?,
                to_json("Star", &m.star)?,
                to_json("MailboxRole", &m.mailbox)?,
                m.body.text(),
                m.body.raw().map(|b| b.to_string()),
                to_json("attachments", &m.attachments)?,
                // What the index will hold: the tokens the query side will ask for, and nothing
                // else. See `crate::sql::message_index`.
                crate::sql::message_index(
                    &m.subject,
                    m.from.as_ref(),
                    &m.to,
                    &m.cc,
                    m.body.text(),
                    &m.attachments,
                ),
                // First stored now; a conflict keeps the first (see migration 0040).
                from_time(now),
                to_json("Hue", &m.flag)?,
                // Bytes held in an `INTEGER`, which is signed: nothing is past `i64::MAX`.
                i64::try_from(m.size()).unwrap_or(i64::MAX),
            ])?;
        for label in &m.labels {
            self.connection()
                .prepare_cached(ADD_LABEL)?
                .execute(params![m.id.to_string(), label.to_string()])?;
        }
        Ok(())
    }

    /// Rebuild the materialized summary for `thread`, or drop it if the thread is now empty.
    ///
    /// A summary that comes out as the one already stored is not written: an upsert rewrites the
    /// row and every index on it even when no column changes, and the commit wakes everything
    /// watching the summaries.
    pub(super) fn refresh_summary(&self, thread: ThreadId) -> Result<(), StoreError> {
        // The writer, not a reader: this runs inside `write_patch`'s transaction and has to
        // see the rows it has just written.
        let messages = self.messages_of(&self.connection(), thread)?;
        if messages.is_empty() {
            self.connection()
                .prepare_cached("DELETE FROM threads WHERE id = ?1")?
                .execute(params![thread.to_string()])?;
            return Ok(());
        }
        let (snooze, pin, mute, follow_up): (String, String, String, String) = self
            .connection()
            .prepare_cached("SELECT snooze, pin, mute, follow_up FROM threads WHERE id = ?1")?
            .query_row(params![thread.to_string()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
        let s = ThreadSummary::derive(
            thread,
            &messages,
            json("Snooze", &snooze)?,
            json("Pin", &pin)?,
            json("Mute", &mute)?,
            json("FollowUp", &follow_up)?,
        );
        // Not empty: asked above.
        let Some(facts) = mail_domain::SortFacts::of(&messages) else {
            return Ok(());
        };
        let mailboxes = to_json("MailboxSet", &s.mailboxes)?;
        let labels = to_json("labels", &s.labels)?;
        // What the summary held before, to know below whether the membership rows still say it.
        let before: Option<(String, String)> = self
            .connection()
            .prepare_cached("SELECT mailboxes, labels FROM thread_summary WHERE thread = ?1")?
            .query_row(params![thread.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let (from_name, from_email) = sender_columns(s.from.as_ref());
        self.connection()
            .prepare_cached(
                "INSERT INTO thread_summary (thread, account, subject, snippet, from_name, from_email,
                     participants, recipients, last_date, message_count, read, star, mailboxes,
                     labels, attachments, snooze, pin, mute, follow_up, sort_subject,
                     sort_sender, size, unread, starred, flag)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,
                     ?20,?21,?22,?23,?24,?25)
                 ON CONFLICT(thread) DO UPDATE SET
                     subject=excluded.subject, snippet=excluded.snippet, from_name=excluded.from_name,
                     from_email=excluded.from_email, participants=excluded.participants,
                     recipients=excluded.recipients, last_date=excluded.last_date,
                     message_count=excluded.message_count, read=excluded.read, star=excluded.star,
                     mailboxes=excluded.mailboxes, labels=excluded.labels,
                     attachments=excluded.attachments, snooze=excluded.snooze, pin=excluded.pin,
                     mute=excluded.mute, follow_up=excluded.follow_up,
                     sort_subject=excluded.sort_subject, sort_sender=excluded.sort_sender,
                     size=excluded.size, unread=excluded.unread, starred=excluded.starred,
                     flag=excluded.flag
                 WHERE (subject, snippet, from_name, from_email, participants, recipients,
                        last_date, message_count, read, star, mailboxes, labels, attachments,
                        snooze, pin, mute, follow_up, sort_subject, sort_sender, size, unread,
                        starred, flag)
                     IS NOT (excluded.subject, excluded.snippet, excluded.from_name,
                        excluded.from_email, excluded.participants, excluded.recipients,
                        excluded.last_date, excluded.message_count, excluded.read,
                        excluded.star, excluded.mailboxes, excluded.labels,
                        excluded.attachments, excluded.snooze, excluded.pin, excluded.mute,
                        excluded.follow_up, excluded.sort_subject, excluded.sort_sender,
                        excluded.size, excluded.unread, excluded.starred, excluded.flag)",
            )?
            .execute(params![
                s.id.to_string(),
                s.account.to_string(),
                s.subject,
                s.snippet,
                from_name,
                from_email,
                to_json("participants", &s.participants)?,
                to_json("recipients", &s.recipients)?,
                from_time(s.last_date),
                i64::from(s.message_count),
                to_json("ReadState", &s.read)?,
                to_json("Star", &s.star)?,
                mailboxes,
                labels,
                to_json("Attachments", &s.attachments)?,
                to_json("Snooze", &s.snooze)?,
                to_json("Pin", &s.pin)?,
                to_json("Mute", &s.mute)?,
                to_json("FollowUp", &s.follow_up)?,
                facts.subject,
                facts.sender,
                i64::try_from(facts.size).unwrap_or(i64::MAX),
                s.read == mail_domain::ReadState::Unread,
                s.star == mail_domain::Star::Starred,
                to_json("Hue", &s.flag)?,
            ])?;
        // Only what changed is rewritten, for the reason the summary itself is not: a write
        // that changes nothing still costs its rows and their indexes.
        if before.as_ref().map(|(m, _)| m) != Some(&mailboxes) {
            let roles: Vec<String> = s.mailboxes.iter().map(|r| r.as_str().to_owned()).collect();
            self.replace_membership("thread_mailbox", "mailbox", thread, &roles)?;
        }
        if before.as_ref().map(|(_, l)| l) != Some(&labels) {
            let ids: Vec<String> = s.labels.iter().map(ToString::to_string).collect();
            self.replace_membership("thread_label", "label", thread, &ids)?;
        }
        Ok(())
    }

    /// Make the rows of `table` for `thread` exactly `members`: the lists of a mailbox or a label
    /// search these instead of reading the summaries' JSON, which no index can reach.
    fn replace_membership(
        &self,
        table: &str,
        column: &str,
        thread: ThreadId,
        members: &[String],
    ) -> Result<(), StoreError> {
        let db = self.connection();
        db.prepare_cached(&format!("DELETE FROM {table} WHERE thread = ?1"))?
            .execute(params![thread.to_string()])?;
        let mut insert = db.prepare_cached(&format!(
            "INSERT OR IGNORE INTO {table} (thread, {column}) VALUES (?1, ?2)"
        ))?;
        for member in members {
            insert.execute(params![thread.to_string(), member])?;
        }
        Ok(())
    }

    /// Write a local patch, atomically, and rebuild whatever summaries it disturbed.
    pub(super) fn write_patch(&self, patch: &Patch, now: Timestamp) -> Result<(), StoreError> {
        let db = self.connection();
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        self.write_patch_in(patch, now)?;
        tx.commit()?;
        Ok(())
    }

    /// [`Self::write_patch`], inside a transaction the caller holds.
    pub(super) fn write_patch_in(&self, patch: &Patch, now: Timestamp) -> Result<(), StoreError> {
        let mut touched = BTreeSet::new();
        for change in &patch.changes {
            if let Some(t) = self.write_change(change, now)? {
                touched.insert(t);
            }
        }
        for thread in touched {
            self.refresh_summary(thread)?;
        }
        Ok(())
    }

    /// Write server truth, then put still-pending local changes back on top.
    ///
    /// Step 3 is the one that matters and the one an obvious implementation omits. Without it,
    /// the poll after a user stars a message sees the server's unstarred value, writes it, and
    /// the star flips back under the cursor. The local change is not wrong — it simply has not
    /// reached the server yet — so server truth is the *base*, not the last word.
    ///
    /// Committed every [`INGEST_CHUNK`] entries rather than once, so the writer is never held
    /// for a whole mailbox: a survey's flags or a band of headers can be thousands long, and
    /// every other write — the click that stars a message — waited for all of it. See
    /// [`chunks`] for why a chunk is as good a unit as the batch. An error stops the ingest at
    /// the chunk it is in; what earlier chunks wrote stays, and the next pass writes the rest.
    /// The error is then [`StoreError::Partial`], carrying the patch of what stayed, so that the
    /// messages that did arrive still meet the rules and the notifications.
    pub(super) fn write_ingest(
        &self,
        account: AccountId,
        ingest: Ingest,
        rows: &[Row],
        now: Timestamp,
    ) -> Result<Ingested, StoreError> {
        let mut changes = Vec::new();
        let mut keys_changed = false;
        // The rows go with the first chunk's transaction, with the messages they were learnt
        // from; a pass that writes nothing else still writes them.
        let mut rows = Some(rows);
        // A UIDVALIDITY reset drops every remote address of the mailbox in the first chunk's
        // transaction. Split, a reader would see a mailbox whose messages have no address until
        // the last chunk lands, so it is written as one.
        let pieces = if ingest.validity == UidValidity::Reset {
            vec![ingest]
        } else {
            chunks(ingest, INGEST_CHUNK)
        };
        for chunk in pieces {
            match self.write_ingest_chunk(account.clone(), chunk, rows.take().unwrap_or(&[]), now) {
                Ok((written, keys)) => {
                    changes.extend(written);
                    keys_changed |= keys;
                }
                Err(cause) if changes.is_empty() => return Err(cause),
                Err(cause) => {
                    return Err(StoreError::Partial {
                        written: Box::new(Patch {
                            id: mail_domain::ChangeId::generate(),
                            changes,
                        }),
                        cause: Box::new(cause),
                    });
                }
            }
            #[cfg(feature = "testing")]
            self.chunk_committed();
        }
        Ok(Ingested {
            patch: Patch {
                id: mail_domain::ChangeId::generate(),
                changes,
            },
            keys_changed,
        })
    }

    /// One chunk of [`Self::write_ingest`], in one transaction: what changed, and whether `rows`
    /// changed the keys held.
    fn write_ingest_chunk(
        &self,
        account: AccountId,
        ingest: Ingest,
        rows: &[Row],
        now: Timestamp,
    ) -> Result<(Vec<Change>, bool), StoreError> {
        let db = self.touch(Topics::SUMMARIES | Topics::LABELS | Topics::CONTACTS);
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        let mut changes: Vec<Change> = Vec::new();
        let mut touched: BTreeSet<ThreadId> = BTreeSet::new();

        // 1. A UIDVALIDITY reset invalidates every uid for this mailbox at once. The messages
        //    stay — they are still real — but nothing may be addressed by the old uids again.
        if ingest.validity == UidValidity::Reset {
            self.connection().execute(
                "DELETE FROM remote_map WHERE account = ?1 AND mailbox = ?2",
                params![account.to_string(), ingest.mailbox.path],
            )?;
            self.forget_destroyed_in(account.clone(), &ingest.mailbox.path)?;
            self.forget_provider_threads_in(account.clone(), &ingest.mailbox.path)?;
        }

        for label in &ingest.labels {
            self.write_change(&Change::LabelUpsert(label.clone()), now)?;
            changes.push(Change::LabelUpsert(label.clone()));
        }

        // 2. Messages. Identity is MessageKey, never RemoteRef: the same message appears in
        //    INBOX and All Mail under different uids, so keying on the ref would store it twice.
        for fetched in &ingest.messages {
            let existing = self.message_by_key(account.clone(), &fetched.key)?;
            let id = match existing {
                Some(id) => {
                    // A message we already hold, arriving again. That is normal and usually a
                    // re-map — but it is ALSO how a body arrives for something fetched
                    // headers-first, and ignoring it outright meant the body pass could never
                    // fill anything in. Found by an end-to-end test, not by review.
                    if let Body::Present { .. } = fetched.message.body {
                        let held = self.body_of(id)?;
                        if matches!(held, Some(Body::Absent) | None) {
                            let mut filled = fetched.message.clone();
                            filled.id = id;
                            // Keep the flags we already hold: the body arriving says nothing
                            // about whether the user has read it.
                            self.fill_body(id, &filled)?;
                            changes.push(Change::MessageUpsert(Box::new(filled)));
                            if let Some(t) = self.thread_of(id)? {
                                touched.insert(t);
                            }
                        }
                    }
                    // A copy in the inbox, of a message first found in a folder.
                    if let Some(held) = self.role_of(id)?
                        && let Some(role) =
                            crate::filing::after_arrival(held, fetched.message.mailbox)
                    {
                        let change = Change::MessageMailbox(id, role);
                        self.write_change(&change, now)?;
                        changes.push(change);
                    }
                    id
                }
                None => {
                    self.upsert_message(&fetched.message, now)?;
                    changes.push(Change::MessageUpsert(Box::new(fetched.message.clone())));
                    touched.insert(fetched.message.thread);
                    fetched.message.id
                }
            };
            self.map_remote(account.clone(), &fetched.remote, id)?;
            self.learn_fetched(account.clone(), id, &fetched.message, Some(fetched.raw))?;
            if let Some(t) = self.thread_of(id)? {
                touched.insert(t);
            }
        }

        // 2a. What the messages taught about keys, against the keys as they stand with these
        //     messages written. A lesson that cannot be kept is no reason to lose the mail it
        //     came with.
        let mut keys_changed = false;
        for row in rows {
            match self.write_row(row, now) {
                Ok(changed) => keys_changed |= changed,
                Err(why) => log::warn!("what a message taught about a key was not kept: {why}"),
            }
        }

        // 3. Flag-only updates, far cheaper than refetching a message.
        //
        //    Only what differs from what is held is written. A pass hands over the flags of every
        //    message in the mailbox, nearly all of them what they were last time, and writing
        //    those back rewrote every summary they belong to, and woke everything watching them,
        //    for nothing.
        for (remote, read, star) in &ingest.flags {
            let Some(held) = self.held_flags(account.clone(), remote)? else {
                continue;
            };
            let mut differs = false;
            if held.read != to_json("ReadState", read)? {
                let change = Change::MessageRead(held.id, *read);
                self.write_change(&change, now)?;
                changes.push(change);
                differs = true;
            }
            if held.star != to_json("Star", star)? {
                let change = Change::MessageStar(held.id, *star);
                self.write_change(&change, now)?;
                changes.push(change);
                differs = true;
            }
            if differs {
                touched.insert(held.thread);
            }
        }

        // 3a. Flag colours, where the server keeps keywords. Where it does not, the list is
        //     empty and the colour held here stands.
        for (remote, hue) in &ingest.flag_colors {
            let Some(held) = self.held_flags(account.clone(), remote)? else {
                continue;
            };
            if held.flag != to_json("Hue", hue)? {
                let change = Change::MessageFlag(held.id, *hue);
                self.write_change(&change, now)?;
                changes.push(change);
                touched.insert(held.thread);
            }
        }

        // 3b. Labels the server reports, where it has them: Gmail, and keywords on a plain IMAP
        //     server.
        //
        //     The list is complete rather than additive, like flags: a label the server no
        //     longer lists has been removed there, and a client that only ever adds accumulates
        //     labels the user deleted years ago. So the difference is applied in both
        //     directions, and only the difference — writing every membership every pass would
        //     fill the change log with nothing.
        //
        //     As keywords, a name is matched by the keyword it makes, and a label with no
        //     keyword is this computer's alone: the server cannot have taken it away.
        let mut keyed =
            if ingest.label_names.is_empty() || !self.labels_as_keywords(account.clone())? {
                None
            } else {
                Some(self.keyed_labels(account.clone())?)
            };
        for (remote, names) in &ingest.label_names {
            let Some(id) = self.message_by_remote(account.clone(), remote)? else {
                continue;
            };
            let mut wanted = Vec::new();
            for name in names {
                let label = match keyed.as_mut() {
                    Some(keyed) => self.label_by_keyword(account.clone(), name, keyed)?,
                    None => Some(self.label_by_name(account.clone(), name)?),
                };
                wanted.extend(label);
            }
            let mut held = self.labels_of(&self.connection(), id)?;
            if let Some(keyed) = &keyed {
                held.retain(|label| keyed.iter().any(|(id, _)| id == label));
            }
            let before = changes.len();
            for label in wanted.iter().filter(|l| !held.contains(l)) {
                let change = Change::MessageLabel(id, *label, Membership::In);
                self.write_change(&change, now)?;
                changes.push(change);
            }
            for label in held.iter().filter(|l| !wanted.contains(l)) {
                let change = Change::MessageLabel(id, *label, Membership::Out);
                self.write_change(&change, now)?;
                changes.push(change);
            }
            if changes.len() > before
                && let Some(t) = self.thread_of(id)?
            {
                touched.insert(t);
            }
        }

        // 3c. The server's own thread ids, held against the address they came with. Threading
        //     reads them when the message arrives, which is after this.
        for (remote, thrid) in &ingest.provider_threads {
            self.hold_provider_thread(account.clone(), remote, thrid)?;
        }

        // 4. Expunged elsewhere. Drop the mapping; drop the message only when no mailbox still
        //    holds it, because vanishing from INBOX is what archiving looks like on Gmail.
        for remote in &ingest.gone {
            // Deleted forever here, and now there too.
            self.forget_destroyed(account.clone(), remote)?;
            self.forget_provider_thread(account.clone(), remote)?;
            if let Some(id) = self.message_by_remote(account.clone(), remote)? {
                let (acct, mailbox, uidvalidity, uid, uidl) = remote_key(account.clone(), remote);
                self.connection()
                    .prepare_cached(
                        "DELETE FROM remote_map WHERE account=?1 AND mailbox=?2
                         AND uidvalidity IS ?3 AND uid IS ?4 AND uidl IS ?5",
                    )?
                    .execute(params![acct, mailbox, uidvalidity, uid, uidl])?;
                let remaining: i64 = self
                    .connection()
                    .prepare_cached("SELECT count(*) FROM remote_map WHERE message = ?1")?
                    .query_row(params![id.to_string()], |r| r.get(0))?;
                if remaining == 0 {
                    if let Some(t) = self.thread_of(id)? {
                        touched.insert(t);
                    }
                    self.write_change(&Change::MessageDelete(id), now)?;
                    changes.push(Change::MessageDelete(id));
                } else if let Some(held) = self.role_of(id)?
                    && let Some(role) = crate::filing::after_leaving(
                        held,
                        &mailbox,
                        &self.mailboxes_of(id)?,
                        &self.folder_roles(account.clone())?,
                    )
                {
                    // Moved out of the inbox by another client, and still held elsewhere.
                    let change = Change::MessageMailbox(id, role);
                    if let Some(t) = self.write_change(&change, now)? {
                        touched.insert(t);
                    }
                    changes.push(change);
                }
            }
        }

        // 5. Re-layer. Server truth is the base; anything the user did that the server has not
        //    confirmed goes back on top of it.
        for thread in &touched {
            for pending in self.pending_for_thread(*thread)? {
                self.write_change(&pending, now)?;
                changes.push(pending);
            }
        }

        // 6. Cursor, so the next sync resumes rather than refetching.
        //
        // Only when this ingest actually knows where the mailbox got to. A header or body batch
        // carries `None`: it was handed a list of messages and fetched them, and never asked
        // the server what exists. Writing a cursor from one of those is how an IMAP account's
        // `UIDVALIDITY`, `UIDNEXT` and `HIGHESTMODSEQ` were destroyed milliseconds after the
        // survey recorded them, on every pass, for ever.
        if let Some(cursor) = &ingest.cursor {
            // Rewritten when the cursor moved, or when the time it was last written has grown
            // stale: `synced_at` is read as progress, so a pass that finds nothing new still has
            // to say it ran, but once a minute says that as well as once a pass.
            self.connection().execute(
                "INSERT INTO sync_state (account, mailbox, cursor, synced_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(account, mailbox) DO UPDATE SET
                     cursor=excluded.cursor, synced_at=excluded.synced_at
                 WHERE sync_state.cursor IS NOT excluded.cursor
                     OR sync_state.synced_at < ?5",
                params![
                    account.to_string(),
                    ingest.mailbox.path,
                    to_json("SyncCursor", cursor)?,
                    sqlite_time(now),
                    sqlite_time(now - jiff::SignedDuration::from_secs(60)),
                ],
            )?;
        }

        for thread in touched {
            self.refresh_summary(thread)?;
        }
        tx.commit()?;
        Ok((changes, keys_changed))
    }

    /// Where the server says messages are filed. See [`crate::Store::refile`].
    pub(super) fn write_refile(
        &self,
        account: AccountId,
        filed: &[(RemoteRef, MailboxRole)],
        now: Timestamp,
    ) -> Result<Patch, StoreError> {
        let db = self.touch(Topics::SUMMARIES);
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        let mut changes: Vec<Change> = Vec::new();
        let mut touched: BTreeSet<ThreadId> = BTreeSet::new();
        for (remote, role) in filed {
            let Some(id) = self.message_by_remote(account.clone(), remote)? else {
                continue;
            };
            if self.role_of(id)? == Some(*role) {
                continue;
            }
            let change = Change::MessageMailbox(id, *role);
            if let Some(t) = self.write_change(&change, now)? {
                touched.insert(t);
            }
            changes.push(change);
        }
        for thread in &touched {
            for pending in self.pending_for_thread(*thread)? {
                self.write_change(&pending, now)?;
                changes.push(pending);
            }
        }
        for thread in touched {
            self.refresh_summary(thread)?;
        }
        tx.commit()?;
        Ok(Patch {
            id: mail_domain::ChangeId::generate(),
            changes,
        })
    }

    /// Keep messages no server holds. See [`crate::Store::import`].
    ///
    /// The message half of [`SqliteStore::write_ingest`] without the `remote_map` row, and with
    /// labels by name made the user's own rather than the provider's.
    pub(super) fn write_import(
        &self,
        account: AccountId,
        import: Import,
        now: Timestamp,
    ) -> Result<Patch, StoreError> {
        let db = self.touch(Topics::SUMMARIES | Topics::LABELS | Topics::CONTACTS);
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        let mut changes: Vec<Change> = Vec::new();
        let mut touched: BTreeSet<ThreadId> = BTreeSet::new();

        for kept in &import.messages {
            let id = match self.message_by_key(account.clone(), &kept.key)? {
                Some(id) => id,
                None => {
                    self.upsert_message(&kept.message, now)?;
                    changes.push(Change::MessageUpsert(Box::new(kept.message.clone())));
                    touched.insert(kept.message.thread);
                    kept.message.id
                }
            };
            // The address book learns from imported mail as from synced mail, once per message.
            self.learn_fetched(account.clone(), id, &kept.message, Some(kept.raw))?;
            if kept.labels.is_empty() {
                continue;
            }
            let held = self.labels_of(&self.connection(), id)?;
            for name in &kept.labels {
                let label = self.label_named(account.clone(), name, LabelOrigin::User)?;
                if held.contains(&label) {
                    continue;
                }
                let change = Change::MessageLabel(id, label, Membership::In);
                self.write_change(&change, now)?;
                changes.push(change);
                if let Some(t) = self.thread_of(id)? {
                    touched.insert(t);
                }
            }
        }

        for thread in touched {
            self.refresh_summary(thread)?;
        }
        tx.commit()?;
        Ok(Patch {
            id: mail_domain::ChangeId::generate(),
            changes,
        })
    }

    /// What body, if any, is held for this message.
    fn body_of(&self, message: MessageId) -> Result<Option<Body>, StoreError> {
        let held: Option<Option<String>> = self
            .reader()
            .prepare_cached("SELECT body_raw FROM messages WHERE id = ?1")?
            .query_row(params![message.to_string()], |r| r.get(0))
            .optional()?;
        Ok(held.map(|raw| match raw {
            Some(_) => Body::Present {
                text: None,
                raw: mail_domain::BlobId::generate(),
            },
            None => Body::Absent,
        }))
    }

    /// Attach a body to a message we already hold, leaving its flags alone.
    ///
    /// Not `upsert_message`: that would also write `read` and `star` from the fetched copy,
    /// and a body arriving says nothing about whether the user has read it.
    fn fill_body(&self, message: MessageId, filled: &Message) -> Result<(), StoreError> {
        let Body::Present { text, raw } = &filled.body else {
            return Ok(());
        };
        // `fts_text` too, or the body never reaches the index: a message fetched headers-first
        // was indexed with a subject and a sender, and this is the moment its text arrives. An
        // end-to-end test caught that the day the index stopped reading `body_text` directly.
        self.connection()
            .prepare_cached(
                "UPDATE messages SET body_text = ?2, body_raw = ?3, attachments = ?4,
                 fts_text = ?5, size = max(?6, server_size) WHERE id = ?1",
            )?
            .execute(params![
                message.to_string(),
                text,
                raw.to_string(),
                to_json("attachments", &filled.attachments)?,
                crate::sql::message_index(
                    &filled.subject,
                    filled.from.as_ref(),
                    &filled.to,
                    &filled.cc,
                    text.as_deref(),
                    &filled.attachments,
                ),
                i64::try_from(filled.size()).unwrap_or(i64::MAX),
            ])?;
        Ok(())
    }

    pub(super) fn message_by_key(
        &self,
        account: AccountId,
        key: &mail_domain::MessageKey,
    ) -> Result<Option<MessageId>, StoreError> {
        let found: Option<String> = self
            .reader()
            .prepare_cached("SELECT id FROM messages WHERE account = ?1 AND msg_key = ?2")?
            .query_row(
                params![account.to_string(), to_json("MessageKey", key)?],
                |r| r.get(0),
            )
            .optional()?;
        found
            .map(|t| uuid("MessageId", &t).map(MessageId::from_uuid))
            .transpose()
    }

    /// What is held of the message at `remote`, as far as a flag update needs to compare it: its
    /// id and thread, and its read state, star and colour as stored, which is the text
    /// [`to_json`] makes of the value, so equal values compare equal as text.
    fn held_flags(
        &self,
        account: AccountId,
        remote: &RemoteRef,
    ) -> Result<Option<HeldFlags>, StoreError> {
        let (acct, mailbox, uidvalidity, uid, uidl) = remote_key(account, remote);
        let found: Option<(String, String, String, String, String)> = self
            .reader()
            .prepare_cached(
                "SELECT m.id, m.thread, m.read, m.star, m.flag
                 FROM remote_map r JOIN messages m ON m.id = r.message
                 WHERE r.account=?1 AND r.mailbox=?2
                 AND r.uidvalidity IS ?3 AND r.uid IS ?4 AND r.uidl IS ?5",
            )?
            .query_row(params![acct, mailbox, uidvalidity, uid, uidl], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?;
        found
            .map(|(id, thread, read, star, flag)| {
                Ok(HeldFlags {
                    id: MessageId::from_uuid(uuid("MessageId", &id)?),
                    thread: ThreadId::from_uuid(uuid("ThreadId", &thread)?),
                    read,
                    star,
                    flag,
                })
            })
            .transpose()
    }

    fn message_by_remote(
        &self,
        account: AccountId,
        remote: &RemoteRef,
    ) -> Result<Option<MessageId>, StoreError> {
        let (acct, mailbox, uidvalidity, uid, uidl) = remote_key(account, remote);
        let found: Option<String> = self
            .reader()
            .prepare_cached(
                "SELECT message FROM remote_map WHERE account=?1 AND mailbox=?2
                 AND uidvalidity IS ?3 AND uid IS ?4 AND uidl IS ?5",
            )?
            .query_row(params![acct, mailbox, uidvalidity, uid, uidl], |r| r.get(0))
            .optional()?;
        found
            .map(|t| uuid("MessageId", &t).map(MessageId::from_uuid))
            .transpose()
    }

    /// Hold the thread id a server gave the message at `remote`. IMAP addresses only.
    fn hold_provider_thread(
        &self,
        account: AccountId,
        remote: &RemoteRef,
        thrid: &str,
    ) -> Result<(), StoreError> {
        let (acct, mailbox, uidvalidity, uid, _) = remote_key(account, remote);
        let (Some(uidvalidity), Some(uid)) = (uidvalidity, uid) else {
            return Ok(());
        };
        self.connection()
            .prepare_cached(
                "INSERT INTO provider_thread (account, mailbox, uidvalidity, uid, thrid)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(account, mailbox, uidvalidity, uid) DO UPDATE SET thrid = excluded.thrid",
            )?
            .execute(params![acct, mailbox, uidvalidity, uid, thrid])?;
        Ok(())
    }

    /// Drop the thread id held for the message at `remote`, once it is gone from the server.
    fn forget_provider_thread(
        &self,
        account: AccountId,
        remote: &RemoteRef,
    ) -> Result<(), StoreError> {
        let (acct, mailbox, uidvalidity, uid, _) = remote_key(account, remote);
        self.connection()
            .prepare_cached(
                "DELETE FROM provider_thread WHERE account=?1 AND mailbox=?2
                 AND uidvalidity IS ?3 AND uid IS ?4",
            )?
            .execute(params![acct, mailbox, uidvalidity, uid])?;
        Ok(())
    }

    /// Drop every thread id held for a mailbox that is renumbered: none of them names anything.
    fn forget_provider_threads_in(&self, account: AccountId, path: &str) -> Result<(), StoreError> {
        self.connection().execute(
            "DELETE FROM provider_thread WHERE account = ?1 AND mailbox = ?2",
            params![account.to_string(), path],
        )?;
        Ok(())
    }

    /// The thread id held for the message at `from` goes with it to `to`, so a later message
    /// that names the same thread id still finds the conversation by the address it has now.
    fn remap_provider_thread(
        &self,
        account: AccountId,
        from: &RemoteRef,
        to: &RemoteRef,
    ) -> Result<(), StoreError> {
        let (_, to_mailbox, to_validity, to_uid, _) = remote_key(account.clone(), to);
        let (Some(to_validity), Some(to_uid)) = (to_validity, to_uid) else {
            // An address with no uid holds no thread id; the old one names nothing now.
            return self.forget_provider_thread(account, from);
        };
        let (acct, mailbox, uidvalidity, uid, _) = remote_key(account, from);
        self.connection()
            .prepare_cached(
                "UPDATE OR REPLACE provider_thread
                 SET mailbox = ?5, uidvalidity = ?6, uid = ?7
                 WHERE account = ?1 AND mailbox = ?2 AND uidvalidity IS ?3 AND uid IS ?4",
            )?
            .execute(params![
                acct,
                mailbox,
                uidvalidity,
                uid,
                to_mailbox,
                to_validity,
                to_uid
            ])?;
        Ok(())
    }

    /// The id of the label called `name` on this account, creating it if it is new.
    ///
    /// `LabelOrigin::Provider`: the server made it, so the user may not rename or delete it here
    /// — that is what the origin is for. The `UNIQUE (account, name)` constraint is what makes
    /// this safe against two passes racing to create the same one.
    fn label_by_name(
        &self,
        account: AccountId,
        name: &str,
    ) -> Result<mail_domain::LabelId, StoreError> {
        self.label_named(account, name, LabelOrigin::Provider)
    }

    /// The label called `name`, created with `origin` if the account has none by that name.
    fn label_named(
        &self,
        account: AccountId,
        name: &str,
        origin: LabelOrigin,
    ) -> Result<mail_domain::LabelId, StoreError> {
        let existing: Option<String> = self
            .connection()
            .prepare_cached("SELECT id FROM labels WHERE account = ?1 AND name = ?2")?
            .query_row(params![account.to_string(), name], |r| r.get(0))
            .optional()?;
        if let Some(id) = existing {
            return uuid("LabelId", &id).map(mail_domain::LabelId::from_uuid);
        }
        let label = mail_domain::Label {
            id: mail_domain::LabelId::generate(),
            account,
            name: name.to_owned(),
            color: None,
            origin,
        };
        self.write_label(&label)?;
        Ok(label.id)
    }

    fn map_remote(
        &self,
        account: AccountId,
        remote: &RemoteRef,
        message: MessageId,
    ) -> Result<(), StoreError> {
        let (acct, mailbox, uidvalidity, uid, uidl) = remote_key(account, remote);
        // Many-to-one on purpose: one message, several mailboxes, several uids.
        // `ON CONFLICT` naming the expression index, not `INSERT OR REPLACE` on the primary
        // key: every row has a NULL in that key (exactly one of uid/uidl is set), SQLite treats
        // NULLs as distinct there, and so nothing ever conflicted. See migration 0002.
        self.connection()
            .prepare_cached(
                "INSERT INTO remote_map
                     (account, mailbox, uidvalidity, uid, uidl, message)
                 VALUES (?1,?2,?3,?4,?5,?6)
                 ON CONFLICT (account, mailbox, COALESCE(uidvalidity, -1),
                              COALESCE(uid, -1), COALESCE(uidl, ''))
                 DO UPDATE SET message = excluded.message",
            )?
            .execute(params![
                acct,
                mailbox,
                uidvalidity,
                uid,
                uidl,
                message.to_string()
            ])?;
        Ok(())
    }

    /// See [`crate::Store::remap`].
    pub(super) fn write_remap(
        &self,
        account: AccountId,
        from: &RemoteRef,
        to: &RemoteRef,
    ) -> Result<(), StoreError> {
        self.remap_destroyed(account.clone(), from, to)?;
        self.remap_provider_thread(account.clone(), from, to)?;
        let Some(message) = self.message_by_remote(account.clone(), from)? else {
            return Ok(());
        };
        let db = self.touch(Topics::SUMMARIES);
        let tx = db.unchecked_transaction()?;
        let (acct, mailbox, uidvalidity, uid, uidl) = remote_key(account.clone(), from);
        self.connection()
            .prepare_cached(
                "DELETE FROM remote_map WHERE account=?1 AND mailbox=?2
                 AND uidvalidity IS ?3 AND uid IS ?4 AND uidl IS ?5",
            )?
            .execute(params![acct, mailbox, uidvalidity, uid, uidl])?;
        // Onto the row a sync may already have written for the new address, if it got there
        // first; the message it names is the one moved either way.
        self.map_remote(account, to, message)?;
        tx.commit()?;
        Ok(())
    }

    /// See [`crate::Store::copied`].
    pub(super) fn write_copied(
        &self,
        account: AccountId,
        from: &RemoteRef,
        to: &RemoteRef,
    ) -> Result<(), StoreError> {
        let Some(message) = self.message_by_remote(account.clone(), from)? else {
            return Ok(());
        };
        if self.message_by_remote(account.clone(), to)?.is_some() {
            return Ok(());
        }
        self.map_remote(account, to, message)
    }

    /// See [`crate::Store::unmap`].
    pub(super) fn write_unmap(
        &self,
        account: AccountId,
        remote: &RemoteRef,
        into: Option<&str>,
    ) -> Result<(), StoreError> {
        // Moved before its deletion was sent, to where nobody said: the deletion has nowhere to
        // go, and the sync that finds the message shows it again.
        self.forget_destroyed(account.clone(), remote)?;
        // And the thread id it was held under: the sync that finds the message states it afresh.
        self.forget_provider_thread(account.clone(), remote)?;
        let Some(message) = self.message_by_remote(account.clone(), remote)? else {
            return Ok(());
        };
        let db = self.touch(Topics::SUMMARIES);
        let tx = db.unchecked_transaction()?;
        let (acct, mailbox, uidvalidity, uid, uidl) = remote_key(account, remote);
        self.connection()
            .prepare_cached(
                "DELETE FROM remote_map WHERE account=?1 AND mailbox=?2
                 AND uidvalidity IS ?3 AND uid IS ?4 AND uidl IS ?5",
            )?
            .execute(params![acct, mailbox, uidvalidity, uid, uidl])?;
        // With no address left it is still mail the server holds, not mail it never had: an
        // operation queued on it before the sync finds it waits for that sync. Moved again while
        // it waited, it is looked for afresh, in the folder this move put it in.
        self.connection()
            .prepare_cached(
                "INSERT OR REPLACE INTO unplaced (account, message, mailbox, syncs, passes)
                 SELECT ?1, ?2, ?3, 0, 0 WHERE NOT EXISTS
                     (SELECT 1 FROM remote_map WHERE account = ?1 AND message = ?2)",
            )?
            .execute(params![acct, message.to_string(), into])?;
        tx.commit()?;
        Ok(())
    }

    /// How long `message` has been looked for, where it was moved to no known address and is
    /// waiting for a sync to find it ([`crate::Store::unmap`]); `None` when it is not waiting.
    pub(super) fn unplaced_of(
        &self,
        account: AccountId,
        message: MessageId,
    ) -> Result<Option<crate::dispatch::Unplaced>, StoreError> {
        Ok(self
            .reader()
            .prepare_cached(
                "SELECT mailbox, syncs, passes FROM unplaced WHERE account = ?1 AND message = ?2",
            )?
            .query_row(params![account.to_string(), message.to_string()], |r| {
                Ok(crate::dispatch::Unplaced {
                    mailbox: r.get(0)?,
                    syncs: r.get(1)?,
                    passes: r.get(2)?,
                })
            })
            .optional()?)
    }

    /// Whether `message` is waiting for a sync to find it.
    pub(super) fn is_unplaced(
        &self,
        account: AccountId,
        message: MessageId,
    ) -> Result<bool, StoreError> {
        Ok(self.unplaced_of(account, message)?.is_some())
    }

    /// See [`crate::Store::unplaced_pass`].
    pub(super) fn count_unplaced_pass(
        &self,
        account: AccountId,
        synced: &[String],
    ) -> Result<(), StoreError> {
        let db = self.touch(Topics::SUMMARIES);
        let tx = db.unchecked_transaction()?;
        let rows = {
            let mut stmt = db.prepare_cached(
                "SELECT message, mailbox, syncs, passes FROM unplaced WHERE account = ?1",
            )?;
            stmt.query_map(params![account.to_string()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    crate::dispatch::Unplaced {
                        mailbox: r.get(1)?,
                        syncs: r.get(2)?,
                        passes: r.get(3)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        for (message, mut unplaced) in rows {
            unplaced.after_pass(synced);
            db.prepare_cached(
                "UPDATE unplaced SET syncs = ?3, passes = ?4 WHERE account = ?1 AND message = ?2",
            )?
            .execute(params![
                account.to_string(),
                message,
                unplaced.syncs,
                unplaced.passes
            ])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Local changes on this thread's messages that the server has not confirmed.
    fn pending_for_thread(&self, thread: ThreadId) -> Result<Vec<Change>, StoreError> {
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT p.changes FROM pending_changes p
             JOIN messages m ON m.id = p.message
             WHERE m.thread = ?1
             ORDER BY p.outbox",
        )?;
        let rows = stmt.query_map(params![thread.to_string()], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for text in rows {
            let batch: Vec<Change> = json("pending changes", &text?)?;
            out.extend(batch);
        }
        Ok(out)
    }
}

/// A message's flags as the store holds them: see [`SqliteStore::held_flags`].
struct HeldFlags {
    id: MessageId,
    thread: ThreadId,
    read: String,
    star: String,
    flag: String,
}
