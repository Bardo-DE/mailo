//! Writing messages. Each function that changes what a thread aggregates refreshes the threads it
//! touched, once each, before it returns.

use std::collections::{BTreeSet, HashMap};

use jiff::Timestamp;
use mail_domain::{
    AccountId, BlobHash, Hue, InviteAnswer, LabelId, MailboxRole, Membership, MessageId, ReadState,
    ReceiptAnswer, Section, Star, ThreadId,
};
use sqlx::query::Query;
use sqlx::sqlite::SqliteArguments;
use sqlx::{QueryBuilder, Row, Sqlite};

use super::lookup::held_by_key;
use super::{Body, Content, Part, Put, Record, thread_of};
use crate::codec::{self, AddressKind, Word};
use crate::search;
use crate::thread::{self, IN_LIST, thread_id};
use crate::transaction::sealed::Sealed;
use crate::{Areas, StoreError, Write};

const INSERT: &str = include_str!("../../sql/message/insert.sql");
const ADDRESS_INSERT: &str = include_str!("../../sql/message/address_insert.sql");
const REF_INSERT: &str = include_str!("../../sql/message/ref_insert.sql");
const LABEL_ADD: &str = include_str!("../../sql/message/label_add.sql");
const LABEL_REMOVE: &str = include_str!("../../sql/message/label_remove.sql");
const ATTACHMENT_INSERT: &str = include_str!("../../sql/message/attachment_insert.sql");
const ATTACHMENTS_DELETE: &str = include_str!("../../sql/message/attachments_delete.sql");
const RECOMPUTE_SIZE: &str = include_str!("../../sql/message/recompute_size.sql");
const SET_READ: &str = include_str!("../../sql/message/set_read.sql");
const SET_STAR: &str = include_str!("../../sql/message/set_star.sql");
const SET_FLAG_HUE: &str = include_str!("../../sql/message/set_flag_hue.sql");
const SET_ROLE: &str = include_str!("../../sql/message/set_role.sql");
const SET_BODY: &str = include_str!("../../sql/message/set_body.sql");
const HOLD_PART: &str = include_str!("../../sql/message/hold_part.sql");
const SERVER_SIZE: &str = include_str!("../../sql/message/server_size.sql");
const RECEIPT_SET: &str = include_str!("../../sql/message/receipt_set.sql");
const INVITE_SET: &str = include_str!("../../sql/message/invite_set.sql");
const HELD_BY: &str = include_str!("../../sql/message/held_by.sql");
const FOUND_MARK: &str = include_str!("../../sql/message/found_mark.sql");
const CONTACTS_COUNTED_MARK: &str = include_str!("../../sql/message/contacts_counted_mark.sql");
const ERASE_SOON: &str = include_str!("../../sql/message/erase_soon.sql");

/// A statement with everything bound but nothing borrowed, so one fn can build it per message.
type Statement = Query<'static, Sqlite, SqliteArguments>;

/// Writes a message the account does not hold; one it holds is not written again.
///
/// A message already held by its headers that arrives whole is filled in ([`Put::Filled`]); one
/// held that arrives in the inbox from a folder it was first found in moves into the inbox
/// ([`mail_logic::filing::after_arrival`]); anything else of the held message stays as it is,
/// its flags and its labels included. `now` is when a message first stored here is stamped.
///
/// The record's labels must exist, and its raw blob, and its held parts' blobs, must be in the
/// blob table. A message written, or filled in, is indexed for search.
pub async fn put(write: &mut Write, record: &Record, now: Timestamp) -> Result<Put, StoreError> {
    put_all(write, std::slice::from_ref(record), now)
        .await?
        .pop()
        .ok_or(StoreError::NotFound { what: "message" })
}

/// [`put`] for a batch: one chunk of an ingest, in the caller's transaction, each thread it
/// touched refreshed once at the end. A caller with more than [`mail_logic::ingest::CHUNK`]
/// messages writes them in chunks of that size, one transaction each.
pub async fn put_all(
    write: &mut Write,
    records: &[Record],
    now: Timestamp,
) -> Result<Vec<Put>, StoreError> {
    let mut touched = BTreeSet::new();
    let mut puts = Vec::with_capacity(records.len());
    for record in records {
        puts.push(put_one(write, record, now, &mut touched).await?);
    }
    let touched: Vec<ThreadId> = touched.into_iter().collect();
    thread::refresh(write, &touched).await?;
    let written: Vec<MessageId> = puts
        .iter()
        .filter_map(|put| match put {
            Put::Inserted(id) | Put::Filled(id) => Some(*id),
            Put::Held(_) => None,
        })
        .collect();
    search::index(write, &written).await?;
    Ok(puts)
}

async fn put_one(
    write: &mut Write,
    record: &Record,
    now: Timestamp,
    touched: &mut BTreeSet<ThreadId>,
) -> Result<Put, StoreError> {
    let Some(held) = held_by_key(write, &record.account, &record.key).await? else {
        insert(write, record, now).await?;
        touched.insert(record.thread);
        return Ok(Put::Inserted(record.id));
    };
    let mut put = Put::Held(held.id);
    if held.headers_only
        && let Body::Whole { raw, text } = &record.body
    {
        fill(write, held.id, *raw, text.as_deref(), &record.parts).await?;
        touched.insert(held.thread);
        put = Put::Filled(held.id);
    }
    if let Some(role) = mail_logic::filing::after_arrival(held.role, record.role) {
        let moved = each(write, &[held.id], |id| {
            sqlx::query(SET_ROLE)
                .bind(id)
                .bind(role.word())
                .bind(codec::millis(now))
        })
        .await?;
        touched.extend(moved.into_iter().map(|(_, thread)| thread));
    }
    Ok(put)
}

async fn insert(write: &mut Write, record: &Record, now: Timestamp) -> Result<(), StoreError> {
    thread::ensure(write, record).await?;
    let id = codec::id_blob(record.id.as_uuid());
    let (key_rfc, key_gmail, key_synthetic) = codec::key_columns(&record.key);
    let (from_name, from_email) = codec::sender_columns(record.from.as_ref());
    let binned =
        matches!(record.role, MailboxRole::Trash | MailboxRole::Spam).then(|| codec::millis(now));
    sqlx::query(INSERT)
        .bind(&id)
        .bind(record.account.as_str())
        .bind(codec::id_blob(record.thread.as_uuid()))
        .bind(key_rfc)
        .bind(key_gmail)
        .bind(key_synthetic)
        .bind(
            record
                .rfc_message_id
                .as_ref()
                .map(|id| id.as_str().to_owned()),
        )
        .bind(record.in_reply_to.as_ref().map(|id| id.as_str().to_owned()))
        .bind(codec::millis(record.date))
        .bind(&record.subject)
        .bind(from_name)
        .bind(from_email)
        .bind(codec::is_read(record.read))
        .bind(codec::is_starred(record.star))
        .bind(record.flag.word())
        .bind(record.role.word())
        .bind(record.body.raw().as_ref().map(codec::hash_blob))
        .bind(record.body.text())
        .bind(codec::millis(now))
        .bind(binned)
        .execute(write.connection())
        .await?;
    let kinds = [
        (AddressKind::ReplyTo, &record.reply_to),
        (AddressKind::To, &record.to),
        (AddressKind::Cc, &record.cc),
        (AddressKind::Bcc, &record.bcc),
    ];
    for (kind, addresses) in kinds {
        for (position, address) in addresses.iter().enumerate() {
            sqlx::query(ADDRESS_INSERT)
                .bind(&id)
                .bind(kind.word())
                .bind(codec::int_of(position as u64))
                .bind(&address.name)
                .bind(address.email.as_str())
                .execute(write.connection())
                .await?;
        }
    }
    for (position, reference) in record.references.iter().enumerate() {
        sqlx::query(REF_INSERT)
            .bind(&id)
            .bind(codec::int_of(position as u64))
            .bind(reference.as_str())
            .execute(write.connection())
            .await?;
    }
    for label in &record.labels {
        sqlx::query(LABEL_ADD)
            .bind(&id)
            .bind(codec::id_blob(label.as_uuid()))
            .execute(write.connection())
            .await?;
    }
    insert_parts(write, &id, &record.parts).await?;
    sqlx::query(RECOMPUTE_SIZE)
        .bind(&id)
        .execute(write.connection())
        .await?;
    write.touch_thread(record.thread);
    Ok(())
}

async fn insert_parts(write: &mut Write, message: &[u8], parts: &[Part]) -> Result<(), StoreError> {
    for (position, part) in parts.iter().enumerate() {
        let (blob, in_raw, remote) = match &part.content {
            Content::Held(hash) => (Some(codec::hash_blob(hash)), None, None),
            Content::InRaw(index) => (None, Some(i64::from(*index)), None),
            Content::Remote(section) => (None, None, Some(section.as_str().to_owned())),
        };
        let (embedded, content_id) = match &part.inline {
            mail_domain::Inline::Attached => (false, None),
            mail_domain::Inline::Embedded { cid } => (true, Some(cid.as_str().to_owned())),
        };
        sqlx::query(ATTACHMENT_INSERT)
            .bind(message)
            .bind(codec::int_of(position as u64))
            .bind(&part.name)
            .bind(&part.mime)
            .bind(codec::int_of(part.size))
            .bind(content_id)
            .bind(embedded)
            .bind(blob)
            .bind(in_raw)
            .bind(remote)
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// Runs a per-message statement that returns the thread of each row it changed, for each of
/// `ids`; those it changed, with their threads.
async fn each(
    write: &mut Write,
    ids: &[MessageId],
    statement: impl Fn(Vec<u8>) -> Statement,
) -> Result<Vec<(MessageId, ThreadId)>, StoreError> {
    let mut changed = Vec::new();
    for id in ids {
        let row = statement(codec::id_blob(id.as_uuid()))
            .fetch_optional(write.connection())
            .await?;
        if let Some(row) = row {
            changed.push((*id, thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?));
        }
    }
    Ok(changed)
}

/// Refreshes the threads of `changed` and says which messages they were.
async fn settle(
    write: &mut Write,
    changed: Vec<(MessageId, ThreadId)>,
) -> Result<Vec<MessageId>, StoreError> {
    let threads: Vec<ThreadId> = changed.iter().map(|(_, thread)| *thread).collect();
    thread::refresh(write, &threads).await?;
    Ok(changed.into_iter().map(|(id, _)| id).collect())
}

/// Marks messages read or unread. The messages that changed, which are those that were not so
/// already; each thread of them is refreshed once.
pub async fn set_read(
    write: &mut Write,
    ids: &[MessageId],
    read: ReadState,
) -> Result<Vec<MessageId>, StoreError> {
    let changed = each(write, ids, |id| {
        sqlx::query(SET_READ).bind(id).bind(codec::is_read(read))
    })
    .await?;
    settle(write, changed).await
}

/// Stars or unstars messages. The messages that changed; each thread of them is refreshed once.
pub async fn set_star(
    write: &mut Write,
    ids: &[MessageId],
    star: Star,
) -> Result<Vec<MessageId>, StoreError> {
    let changed = each(write, ids, |id| {
        sqlx::query(SET_STAR).bind(id).bind(codec::is_starred(star))
    })
    .await?;
    settle(write, changed).await
}

/// Gives each message the colour beside it. The messages that changed; each thread of them is
/// refreshed once.
pub async fn set_flag(
    write: &mut Write,
    hues: &[(MessageId, Hue)],
) -> Result<Vec<MessageId>, StoreError> {
    let mut changed = Vec::new();
    for (id, hue) in hues {
        changed.extend(
            each(write, &[*id], |id| {
                sqlx::query(SET_FLAG_HUE).bind(id).bind(hue.word())
            })
            .await?,
        );
    }
    settle(write, changed).await
}

/// What a server says of messages' flags: each message's read state and star, written only
/// where it differs from what is held. The messages that changed; each thread of them is
/// refreshed once.
pub async fn sync_flags(
    write: &mut Write,
    flags: &[(MessageId, ReadState, Star)],
) -> Result<Vec<MessageId>, StoreError> {
    let mut changed = Vec::new();
    for (id, read, star) in flags {
        changed.extend(
            each(write, &[*id], |id| {
                sqlx::query(SET_READ).bind(id).bind(codec::is_read(*read))
            })
            .await?,
        );
        changed.extend(
            each(write, &[*id], |id| {
                sqlx::query(SET_STAR)
                    .bind(id)
                    .bind(codec::is_starred(*star))
            })
            .await?,
        );
    }
    let mut ids: Vec<MessageId> = Vec::new();
    for id in settle(write, changed).await? {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Files messages in `role`. A message moved into Trash or Spam is binned from `now`; one moved
/// out is not. The messages that changed; each thread of them is refreshed once.
pub async fn set_role(
    write: &mut Write,
    ids: &[MessageId],
    role: MailboxRole,
    now: Timestamp,
) -> Result<Vec<MessageId>, StoreError> {
    let changed = each(write, ids, |id| {
        sqlx::query(SET_ROLE)
            .bind(id)
            .bind(role.word())
            .bind(codec::millis(now))
    })
    .await?;
    settle(write, changed).await
}

/// Puts labels on messages and takes them off, each change by message and label. A label that is
/// already on, or already off, changes nothing. The messages that changed; each thread of them
/// is refreshed once. [`StoreError::Conflict`] for a label or a message that does not exist.
pub async fn change_labels(
    write: &mut Write,
    changes: &[(MessageId, LabelId, Membership)],
) -> Result<Vec<MessageId>, StoreError> {
    let mut threads: HashMap<MessageId, Option<ThreadId>> = HashMap::new();
    let mut changed: Vec<(MessageId, ThreadId)> = Vec::new();
    for (message, label, membership) in changes {
        let statement = match membership {
            Membership::In => LABEL_ADD,
            Membership::Out => LABEL_REMOVE,
        };
        let done = sqlx::query(statement)
            .bind(codec::id_blob(message.as_uuid()))
            .bind(codec::id_blob(label.as_uuid()))
            .execute(write.connection())
            .await?;
        if done.rows_affected() == 0 {
            continue;
        }
        let thread = match threads.get(message) {
            Some(thread) => *thread,
            None => {
                let thread = thread_of(write, *message).await?;
                threads.insert(*message, thread);
                thread
            }
        };
        if let Some(thread) = thread {
            changed.push((*message, thread));
        }
    }
    if !changed.is_empty() {
        write.touch(Areas::LABELS);
    }
    let mut ids: Vec<MessageId> = Vec::new();
    for id in settle(write, changed).await? {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Sets what a message was fetched as: its bytes and the plain text made of them, and its parts
/// as the whole message shows them, which replace those the headers showed. Its size is made
/// again, its thread refreshed and its search index made again. [`StoreError::NotFound`] when
/// there is no such message.
pub async fn set_body(
    write: &mut Write,
    id: MessageId,
    raw: BlobHash,
    text: Option<&str>,
    parts: &[Part],
) -> Result<(), StoreError> {
    let thread = fill(write, id, raw, text, parts).await?;
    thread::refresh(write, &[thread]).await?;
    search::index(write, &[id]).await
}

/// [`set_body`] without the refresh, for the writes that refresh once at the end.
async fn fill(
    write: &mut Write,
    id: MessageId,
    raw: BlobHash,
    text: Option<&str>,
    parts: &[Part],
) -> Result<ThreadId, StoreError> {
    let key = codec::id_blob(id.as_uuid());
    let row = sqlx::query(SET_BODY)
        .bind(&key)
        .bind(codec::hash_blob(&raw))
        .bind(text)
        .fetch_optional(write.connection())
        .await?
        .ok_or(StoreError::NotFound { what: "message" })?;
    sqlx::query(ATTACHMENTS_DELETE)
        .bind(&key)
        .execute(write.connection())
        .await?;
    insert_parts(write, &key, parts).await?;
    sqlx::query(RECOMPUTE_SIZE)
        .bind(&key)
        .execute(write.connection())
        .await?;
    thread_id(&row.try_get::<Vec<u8>, _>("thread")?)
}

/// The part of a message that was left on the server as `section` has arrived: it is `blob`, and
/// `size` bytes. The message's size is made again, and its thread refreshed, since a thread
/// sorts by the size of its newest message. [`StoreError::NotFound`] for a message with no remote
/// part by that section, since the caller fetched something in order to put it there.
pub async fn hold_part(
    write: &mut Write,
    id: MessageId,
    section: &Section,
    blob: BlobHash,
    size: u64,
) -> Result<(), StoreError> {
    let key = codec::id_blob(id.as_uuid());
    let done = sqlx::query(HOLD_PART)
        .bind(&key)
        .bind(section.as_str())
        .bind(codec::hash_blob(&blob))
        .bind(codec::int_of(size))
        .execute(write.connection())
        .await?;
    crate::account::changed(done, "part")?;
    sqlx::query(RECOMPUTE_SIZE)
        .bind(&key)
        .execute(write.connection())
        .await?;
    let thread = thread_of(write, id)
        .await?
        .ok_or(StoreError::NotFound { what: "message" })?;
    thread::refresh(write, &[thread]).await
}

/// Keeps the size the server gave each message, in bytes. A message held by its headers alone
/// has no text and no parts to size it by; the size kept is the larger of this and what is held,
/// so a body or part arriving later only sharpens it. A message not held is left out. Each thread
/// of the messages is refreshed once.
pub async fn hold_server_sizes(
    write: &mut Write,
    sizes: &[(MessageId, u64)],
) -> Result<(), StoreError> {
    let mut changed = Vec::new();
    for (id, size) in sizes {
        changed.extend(
            each(write, &[*id], |id| {
                sqlx::query(SERVER_SIZE).bind(id).bind(codec::int_of(*size))
            })
            .await?,
        );
    }
    settle(write, changed).await.map(|_| ())
}

/// Removes messages, with their addresses, references, labels and parts, and says which of them
/// were held. A thread left with no message goes too. Each thread is refreshed once. The search
/// index forgets the messages returned.
pub async fn delete(write: &mut Write, ids: &[MessageId]) -> Result<Vec<MessageId>, StoreError> {
    let mut found: Vec<(MessageId, ThreadId)> = Vec::new();
    for chunk in ids.chunks(IN_LIST) {
        let mut query = QueryBuilder::<Sqlite>::new("SELECT id, thread FROM message WHERE id IN (");
        push_message_ids(&mut query, chunk);
        query.push(")");
        for row in query.build().fetch_all(write.connection()).await? {
            found.push((
                super::message_id(&row.try_get::<Vec<u8>, _>("id")?)?,
                thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?,
            ));
        }
    }
    // Forgotten while they are held: the index is keyed by a row id only the message row knows.
    let held: Vec<MessageId> = found.iter().map(|(id, _)| *id).collect();
    search::forget(write, &held).await?;
    for chunk in ids.chunks(IN_LIST) {
        let mut query = QueryBuilder::<Sqlite>::new("DELETE FROM message WHERE id IN (");
        push_message_ids(&mut query, chunk);
        query.push(")");
        query.build().execute(write.connection()).await?;
    }
    settle(write, found).await
}

fn push_message_ids(query: &mut QueryBuilder<Sqlite>, ids: &[MessageId]) {
    let mut list = query.separated(", ");
    for id in ids {
        list.push_bind(codec::id_blob(id.as_uuid()));
    }
}

/// Records what the person answered a read-receipt request. The first answer stands: a message
/// is asked once, and a second answer is what recording the first prevents. The answer that
/// stands. [`StoreError::NotFound`] when there is no such message.
pub async fn answer_receipt(
    write: &mut Write,
    id: MessageId,
    answer: ReceiptAnswer,
    now: Timestamp,
) -> Result<ReceiptAnswer, StoreError> {
    sqlx::query(RECEIPT_SET)
        .bind(codec::id_blob(id.as_uuid()))
        .bind(answer.word())
        .bind(codec::millis(now))
        .execute(write.connection())
        .await?;
    let held = super::receipt_answer(write, id)
        .await?
        .ok_or(StoreError::NotFound { what: "message" })?;
    touch_thread_of(write, id).await?;
    Ok(held)
}

/// Records what the person answered a calendar invitation. A new answer replaces the last: a
/// person may change their mind about a meeting. [`StoreError::NotFound`] when there is no such
/// message.
pub async fn answer_invite(write: &mut Write, answer: &InviteAnswer) -> Result<(), StoreError> {
    let done = sqlx::query(INVITE_SET)
        .bind(codec::id_blob(answer.message.as_uuid()))
        .bind(answer.attendance.word())
        .bind(codec::int_of(u64::from(answer.sequence)))
        .bind(&answer.comment)
        .bind(codec::millis(answer.answered_at))
        .execute(write.connection())
        .await?;
    crate::account::changed(done, "message")?;
    touch_thread_of(write, answer.message).await
}

/// Records that these messages of `account` came here because a search of the server found
/// them. The first time stands. [`StoreError::NotFound`] for a message the account does not
/// hold, and then nothing is marked.
pub async fn mark_found(
    write: &mut Write,
    account: &AccountId,
    ids: &[MessageId],
    now: Timestamp,
) -> Result<(), StoreError> {
    for id in ids {
        let held = sqlx::query(HELD_BY)
            .bind(codec::id_blob(id.as_uuid()))
            .bind(account.as_str())
            .fetch_optional(write.connection())
            .await?;
        if held.is_none() {
            return Err(StoreError::NotFound { what: "message" });
        }
    }
    for id in ids {
        sqlx::query(FOUND_MARK)
            .bind(codec::id_blob(id.as_uuid()))
            .bind(codec::millis(now))
            .execute(write.connection())
            .await?;
        touch_thread_of(write, *id).await?;
    }
    Ok(())
}

/// Marks a message as learned from by the address book. Whether this was the first time, which
/// is when it is to be learned from.
pub async fn mark_contacts_counted(write: &mut Write, id: MessageId) -> Result<bool, StoreError> {
    let done = sqlx::query(CONTACTS_COUNTED_MARK)
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Asks for messages in Trash to be erased soon. A message elsewhere is left alone.
pub async fn erase_soon(
    write: &mut Write,
    ids: &[MessageId],
    now: Timestamp,
) -> Result<(), StoreError> {
    for id in ids {
        let done = sqlx::query(ERASE_SOON)
            .bind(codec::id_blob(id.as_uuid()))
            .bind(codec::millis(now))
            .execute(write.connection())
            .await?;
        if done.rows_affected() > 0 {
            touch_thread_of(write, *id).await?;
        }
    }
    Ok(())
}

async fn touch_thread_of(write: &mut Write, id: MessageId) -> Result<(), StoreError> {
    if let Some(thread) = thread_of(write, id).await? {
        write.touch_thread(thread);
    }
    Ok(())
}
