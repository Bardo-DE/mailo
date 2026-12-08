//! The outbox: resolving remote intent, queueing it, and settling it.
//!
//! `Op::apply` states a [`RemoteIntent`] in local
//! ids because it cannot do otherwise — `RemoteRef` needs `remote_map`'s many-to-one mapping,
//! and `ProtoOp::SetLabels` needs server-side label names. Both tables exist here and nowhere
//! else, so this is the only place the resolution can happen.

use super::SqliteStore;
use super::row::{from_time, json, to_json};
use crate::changes::Topics;
use crate::dispatch::{Answered, Place};
use crate::{Dispatch, OutboxEntry, Settle, StoreError};
use jiff::{SignedDuration, Timestamp};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::{
    FolderWork, MessageId, OutboxId, Patch, ProtoOp, RemoteIntent, RemoteRef, Retry,
};
use rusqlite::{OptionalExtension, params};

/// The wait before retrying an operation that has failed `attempts` times before this failure:
/// 1s, 2s, 4s … capped at an hour.
///
/// Capped rather than unbounded because the common cause is a laptop lid, and a user who opens
/// it after a long flight should not wait a day for their mail. The memory store uses it too.
pub(crate) fn backoff(attempts: u32) -> SignedDuration {
    let wait = mail_domain::retry::backoff(
        attempts.saturating_add(1),
        std::time::Duration::from_secs(1),
        std::time::Duration::from_secs(3600),
    );
    SignedDuration::try_from(wait).unwrap_or(SignedDuration::MAX)
}

impl SqliteStore {
    /// Every way the server can address these messages.
    ///
    /// Several per message is normal and correct: a Gmail message marked read must be marked
    /// read in INBOX *and* in All Mail, or the next sync reports it unread again.
    pub(super) fn refs_for(
        &self,
        account: AccountId,
        messages: &[MessageId],
    ) -> Result<Vec<RemoteRef>, StoreError> {
        let mut out = Vec::new();
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT mailbox, uidvalidity, uid, uidl FROM remote_map
             WHERE account = ?1 AND message = ?2",
        )?;
        for id in messages {
            let rows = stmt.query_map(
                params![account.to_string(), id.to_string()],
                super::remote_columns,
            )?;
            for row in rows {
                out.push(super::remote_from_columns(row?)?);
            }
        }
        Ok(out)
    }

    fn label_names(&self, labels: &[mail_domain::LabelId]) -> Result<Vec<String>, StoreError> {
        let mut out = Vec::new();
        let db = self.reader();
        let mut stmt = db.prepare_cached("SELECT name FROM labels WHERE id = ?1")?;
        for id in labels {
            let name: Option<String> = stmt
                .query_row(params![id.to_string()], |r| r.get(0))
                .optional()?;
            // A label we do not know is not an error: it may have been deleted between the
            // user's click and the outbox draining. Sending an unknown name would be worse.
            if let Some(name) = name {
                out.push(name);
            }
        }
        Ok(out)
    }

    /// Where `message` is on the server now.
    fn addresses_now(&self, account: AccountId, message: MessageId) -> Result<Place, StoreError> {
        let held: bool = self.reader().query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE id = ?1)",
            params![message.to_string()],
            |r| r.get(0),
        )?;
        if !held {
            // Destroyed here and not yet on the server: still there, at the addresses kept for
            // it, so the deletion is sent to them and waits behind what was queued before it.
            let kept = self.destroyed_of(account, message)?;
            return Ok(if kept.is_empty() {
                Place::Gone
            } else {
                Place::At(kept)
            });
        }
        let found = self.refs_for(account.clone(), &[message])?;
        if found.is_empty()
            && let Some(unplaced) = self.unplaced_of(account, message)?
        {
            return Ok(Place::Unplaced(unplaced));
        }
        Ok(Place::At(found))
    }

    /// Whether any of `messages` is waiting for a sync to find where a move put it.
    fn any_unplaced(&self, account: AccountId, messages: &[MessageId]) -> Result<bool, StoreError> {
        for message in messages {
            if self.is_unplaced(account.clone(), *message)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Turn intent into a wire operation, or `None` when there is nothing to say.
    pub(super) fn resolve_intent(
        &self,
        account: AccountId,
        intent: &RemoteIntent,
    ) -> Result<Option<ProtoOp>, StoreError> {
        // A submission addresses no existing message — it *is* the new one — so it needs no
        // `remote_map` lookup and must not be dropped by the "no remote address" rule below.
        // Nor does folder work, which names mailboxes rather than messages, nor an upload, whose
        // bytes are the new message, nor a draft's copy, found on the server by its Message-ID.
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
        // Normal, not exceptional: a message composed locally and not yet sent has no server
        // address at all. One the server moved to where it did not say has none either, but is
        // there: queued with no address, it waits to be addressed when the sync finds it.
        if remotes.is_empty() && !self.any_unplaced(account, messages)? {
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
                add: self.label_names(add)?,
                remove: self.label_names(remove)?,
            },
            RemoteIntent::AddKeyword { keyword, .. } => ProtoOp::AddKeyword {
                remotes,
                keyword: *keyword,
            },
            // The label's name is the folder's path. A label deleted since the op was queued
            // leaves nothing to file into, and nothing is sent.
            RemoteIntent::File { label, .. } => {
                match self.label_names(std::slice::from_ref(label))?.pop() {
                    Some(folder) => ProtoOp::File { remotes, folder },
                    None => return Ok(None),
                }
            }
            // As filing: the label's name is the folder's path.
            RemoteIntent::Copy { label, .. } => {
                match self.label_names(std::slice::from_ref(label))?.pop() {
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

    pub(super) fn queue(
        &self,
        account: AccountId,
        intent: RemoteIntent,
        undo: &Patch,
        now: Timestamp,
    ) -> Result<Option<OutboxId>, StoreError> {
        // Taken before the reads that decide what is queued, so they read through it: where a
        // message is addressed and what is written about it are one answer, not two.
        let db = self.touch(Topics::OUTBOX);
        let tx = db.unchecked_transaction()?;
        let queued = self.queue_in(account, intent, undo, None, now)?;
        tx.commit()?;
        Ok(queued)
    }

    /// [`Self::queue`], inside a transaction the caller holds, for the act whose patch was
    /// `forward`.
    pub(super) fn queue_in(
        &self,
        account: AccountId,
        intent: RemoteIntent,
        undo: &Patch,
        forward: Option<mail_domain::UndoId>,
        now: Timestamp,
    ) -> Result<Option<OutboxId>, StoreError> {
        let Some(op) = self.resolve_intent(account.clone(), &intent)? else {
            return Ok(None);
        };
        let messages = crate::dispatch::addressed(&intent, &|m: MessageId| {
            Ok(!self.refs_for(account.clone(), &[m])?.is_empty()
                || self.is_unplaced(account.clone(), m)?)
        })?;
        let messages = if messages.is_empty() {
            None
        } else {
            Some(to_json("messages", &messages)?)
        };
        // A draft's copy on the server is only ever its latest: an upload still waiting is
        // stale once another is queued, or once the draft is sent or discarded, and goes. One
        // already under way when it goes runs to its end and settles into nothing (`settle`);
        // what it put there is found and removed by the operation queued here.
        // A new upload takes over the place of the one it replaces in the backoff too: a server
        // that refuses them is not asked again at every autosave.
        let (mut attempts, mut next_attempt) = (0_u32, now);
        if let Some(draft) = crate::dispatch::draft_copy_of(&intent) {
            let stale: Vec<(i64, u32, String)> = {
                let db = self.connection();
                let mut stmt = db.prepare(
                    "SELECT id, attempts, next_attempt FROM outbox WHERE account = ?1
                         AND json_extract(op, '$.kind') = 'keep_draft'
                         AND json_extract(op, '$.v.draft') = ?2",
                )?;
                stmt.query_map(params![account.to_string(), draft.to_string()], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<Result<_, _>>()?
            };
            for (id, tried, due) in &stale {
                if matches!(intent, RemoteIntent::KeepDraft { .. }) {
                    attempts = attempts.max(*tried);
                    next_attempt = next_attempt.max(super::row::time("next_attempt", due)?);
                }
                self.connection()
                    .execute("DELETE FROM outbox WHERE id = ?1", params![id])?;
                self.replaced
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(*id);
            }
        }
        self.connection().execute(
            "INSERT INTO outbox (account, op, undo, attempts, next_attempt, created_at, messages,
                                forward_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                account.to_string(),
                to_json("ProtoOp", &op)?,
                to_json("Patch", undo)?,
                attempts,
                from_time(next_attempt),
                from_time(now),
                messages,
                forward.map(|id| id.to_string()),
            ],
        )?;
        let id = OutboxId::from_i64(self.connection().last_insert_rowid());
        // Kept before the caller removes the messages, which takes their `remote_map` rows.
        if let RemoteIntent::Destroy { messages } = &intent {
            for message in messages {
                for remote in self.refs_for(account.clone(), &[*message])? {
                    self.keep_destroyed(account.clone(), *message, &remote, id)?;
                }
            }
        }
        for (message, changes) in crate::pending::pending_of(&intent) {
            if changes.is_empty() {
                continue;
            }
            self.connection().execute(
                "INSERT OR REPLACE INTO pending_changes (message, outbox, changes)
                 VALUES (?1, ?2, ?3)",
                params![
                    message.to_string(),
                    id.as_i64(),
                    to_json("pending changes", &changes)?,
                ],
            )?;
        }
        Ok(Some(id))
    }

    pub(super) fn due(
        &self,
        account: AccountId,
        now: Timestamp,
    ) -> Result<Vec<OutboxEntry>, StoreError> {
        // Insertion order, not next_attempt order. Two operations on one thread must reach the
        // server in the order the user performed them, or the result is whichever won the race.
        let db = self.reader();
        let mut stmt = db.prepare_cached(
            "SELECT id, op, undo, attempts, next_attempt, messages, forward_id FROM outbox
             WHERE account = ?1 AND next_attempt <= ?2 ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![account.to_string(), from_time(now)], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let lookup = |m: MessageId| self.addresses_now(account.clone(), m);
        let mut out = Vec::new();
        for (id, op, undo, attempts, next, messages, forward) in rows {
            let queued: ProtoOp = json("ProtoOp", &op)?;
            // Where it would go now. One that would wait is listed as it was queued.
            let op = match crate::dispatch::own(queued.clone(), &messages_from(messages)?, &lookup)?
            {
                Dispatch::Send(op) => op,
                Dispatch::Wait | Dispatch::Moot | Dispatch::Lost(_) => queued,
            };
            out.push(OutboxEntry {
                id: OutboxId::from_i64(id),
                account: account.clone(),
                op,
                undo: json("Patch", &undo)?,
                forward: forward
                    .map(|text| {
                        super::row::uuid("forward_id", &text).map(mail_domain::UndoId::from_uuid)
                    })
                    .transpose()?,
                attempts: attempts as u32,
                next_attempt: super::row::time("next_attempt", &next)?,
            });
        }
        Ok(out)
    }

    /// See [`crate::Store::outbox_dispatch`].
    pub(super) fn dispatch(&self, id: OutboxId) -> Result<Dispatch, StoreError> {
        let row: Option<(String, String, Option<String>)> = self
            .reader()
            .query_row(
                "SELECT account, op, messages FROM outbox WHERE id = ?1",
                params![id.as_i64()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((account, op, messages)) = row else {
            return Ok(Dispatch::Wait);
        };
        let account = account_id_from_uuid(super::row::uuid("AccountId", &account)?);
        let earlier = {
            let db = self.reader();
            let mut stmt = db.prepare_cached(
                "SELECT messages FROM outbox
                 WHERE account = ?1 AND id < ?2 AND messages IS NOT NULL ORDER BY id",
            )?;
            let rows = stmt.query_map(params![account.to_string(), id.as_i64()], |r| {
                r.get::<_, String>(0)
            })?;
            let mut earlier = Vec::new();
            for text in rows {
                earlier.push(messages_from(Some(text?))?);
            }
            earlier
        };
        let lookup = |m: MessageId| self.addresses_now(account.clone(), m);
        crate::dispatch::in_queue(
            &earlier,
            json("ProtoOp", &op)?,
            &messages_from(messages)?,
            &lookup,
        )
    }

    /// See [`crate::Store::outbox_next`].
    pub(super) fn next_fresh(
        &self,
        account: AccountId,
        after: Timestamp,
    ) -> Result<Option<Timestamp>, StoreError> {
        let next: Option<String> = self.reader().query_row(
            "SELECT min(next_attempt) FROM outbox
             WHERE account = ?1 AND attempts = 0 AND next_attempt > ?2",
            params![account.to_string(), from_time(after)],
            |r| r.get(0),
        )?;
        next.map(|at| super::row::time("next_attempt", &at))
            .transpose()
    }

    pub(super) fn settle(
        &self,
        id: OutboxId,
        settle: Settle,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let db = self.touch(Topics::OUTBOX);
        let tx = db.unchecked_transaction()?;
        self.settle_in(id, settle, now)?;
        tx.commit()?;
        Ok(())
    }

    /// [`Self::settle`], inside a transaction the caller holds.
    pub(super) fn settle_in(
        &self,
        id: OutboxId,
        settle: Settle,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        // Taken out of the outbox while it ran: a draft's upload that a later one replaced
        // (`queue`). Whatever it did is the later one's to correct, and there is no row to settle.
        let held: bool = self.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM outbox WHERE id = ?1)",
            params![id.as_i64()],
            |r| r.get(0),
        )?;
        if !held {
            // Only an upload of a draft that a later one replaced while it ran has no row.
            let replaced = self
                .replaced
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(&id.as_i64());
            return if replaced {
                Ok(())
            } else {
                Err(StoreError::db(format!("no such outbox entry: {id}")))
            };
        }
        match settle {
            Settle::Ok => {
                self.settle_destroyed(id, Answered::Done)?;
                // A deleted mailbox's addresses are let go of only once the server agrees.
                let (account, op): (String, String) = self.connection().query_row(
                    "SELECT account, op FROM outbox WHERE id = ?1",
                    params![id.as_i64()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let account = account_id_from_uuid(super::row::uuid("AccountId", &account)?);
                match json("ProtoOp", &op)? {
                    ProtoOp::Folder(FolderWork::Delete { path, .. }) => {
                        self.forget_mailbox(account, &path)?;
                    }
                    // Sent: its recipients were written to, whatever else happens to the copy.
                    ProtoOp::Submit {
                        draft,
                        mail_from,
                        rcpt_to,
                        ..
                    } => self.learn_submission(account, draft, &mail_from, &rcpt_to, now)?,
                    _ => {}
                }
                // Confirmed. The local value and the server's now agree, so it is no longer
                // pending and must not be re-layered over the next ingest.
                self.drop_entry(id)?;
            }
            Settle::Failed { reason, retry } => match retry {
                Retry::Now | Retry::After(_) => {
                    let attempts: i64 = self.connection().query_row(
                        "SELECT attempts FROM outbox WHERE id = ?1",
                        params![id.as_i64()],
                        |r| r.get(0),
                    )?;
                    let floor = match retry {
                        Retry::After(d) => {
                            SignedDuration::try_from(d).unwrap_or(SignedDuration::ZERO)
                        }
                        _ => SignedDuration::ZERO,
                    };
                    let wait = backoff(attempts as u32).max(floor);
                    self.connection().execute(
                        "UPDATE outbox SET attempts = attempts + 1, next_attempt = ?2,
                             last_error = ?3 WHERE id = ?1",
                        params![id.as_i64(), from_time(now + wait), reason],
                    )?;
                }
                Retry::NeedsReauth | Retry::NeedsGrant => {
                    // Keep it queued and keep it pending: the user's change is not wrong, the
                    // credential is. Park it far enough out that it is not retried in a loop,
                    // and let the runtime surface the reauth prompt.
                    self.connection().execute(
                        "UPDATE outbox SET next_attempt = ?2, last_error = ?3 WHERE id = ?1",
                        params![
                            id.as_i64(),
                            from_time(now + SignedDuration::from_hours(24)),
                            reason
                        ],
                    )?;
                }
                // The server will refuse this forever. Undo the optimistic local change, or the
                // user is left looking at a state that will never become true.
                Retry::Fatal(_) => {
                    self.settle_destroyed(id, Answered::Refused)?;
                    self.undo_entry(id, &[], now)?;
                }
            },
            // As a refusal, except for what the server did do. What it did
            // destroy it no longer lists, so no address needs keeping for that either.
            Settle::InPart { done } => {
                self.settle_destroyed(id, Answered::Refused)?;
                self.undo_entry(id, &done, now)?;
            }
        }
        Ok(())
    }

    /// Take the entry an act queued out of the outbox, if the server has not been tried with
    /// it: settled as refused, which puts back its undo and drops what it held pending. The act
    /// is named by the id of its patch; an entry queued before acts were named is found by its
    /// undo being `inverse`. Does nothing when there is no such entry, or it has been tried.
    pub(super) fn withdraw_in(
        &self,
        forward: mail_domain::UndoId,
        inverse: &Patch,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let found: Vec<(i64, String, Option<String>)> = {
            let db = self.connection();
            let mut stmt = db.prepare(
                "SELECT id, undo, forward_id FROM outbox WHERE attempts = 0
                   AND (forward_id = ?1 OR forward_id IS NULL) ORDER BY id",
            )?;
            stmt.query_map(params![forward.to_string()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<Result<_, _>>()?
        };
        let Some(id) = found.iter().find_map(|(id, undo, named)| {
            let same =
                named.is_some() || json::<Patch>("Patch", undo).is_ok_and(|undo| &undo == inverse);
            same.then_some(*id)
        }) else {
            return Ok(());
        };
        self.settle_in(
            OutboxId::from_i64(id),
            Settle::Failed {
                reason: "taken back before it was sent".to_owned(),
                retry: Retry::Fatal("taken back".to_owned()),
            },
            now,
        )
    }

    /// Drop entry `id` and put back its undo, except the changes about `done`.
    fn undo_entry(
        &self,
        id: OutboxId,
        done: &[MessageId],
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let undo: String = self.connection().query_row(
            "SELECT undo FROM outbox WHERE id = ?1",
            params![id.as_i64()],
            |r| r.get(0),
        )?;
        let patch: Patch = json("Patch", &undo)?;
        self.drop_entry(id)?;
        for change in crate::undo_rest(&patch, done) {
            if let Some(thread) = self.write_change(change, now)? {
                self.refresh_summary(thread)?;
            }
        }
        Ok(())
    }

    fn drop_entry(&self, id: OutboxId) -> Result<(), StoreError> {
        // pending_changes cascades on the foreign key, but be explicit: a stale pending row
        // would be silently re-applied over every future ingest.
        self.connection().execute(
            "DELETE FROM pending_changes WHERE outbox = ?1",
            params![id.as_i64()],
        )?;
        self.connection()
            .execute("DELETE FROM outbox WHERE id = ?1", params![id.as_i64()])?;
        Ok(())
    }
}

/// The `messages` column: which messages an entry is about, none when it names none.
fn messages_from(text: Option<String>) -> Result<Vec<MessageId>, StoreError> {
    text.map_or(Ok(Vec::new()), |text| json("messages", &text))
}
