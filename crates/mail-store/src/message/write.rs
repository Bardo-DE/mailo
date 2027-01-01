//! Writing messages. Each function that changes what a thread aggregates refreshes the threads it
//! touched, once each, before it returns.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use jiff::Timestamp;
use mail_domain::{
    AccountId, BlobHash, Hue, InviteAnswer, LabelId, MailboxRole, Membership, MessageId,
    MessageKey, ReadState, ReceiptAnswer, ReplyMark, ReplyMarks, Section, Star, ThreadId,
};
use sqlx::query::Query;
use sqlx::query_builder::Separated;
use sqlx::sqlite::SqliteArguments;
use sqlx::{QueryBuilder, Row, Sqlite};

use super::lookup::held_by_key;
use super::{Body, Content, Part, Put, Record, thread_of};
use crate::codec::{self, AddressKind, Word, unreadable};
use crate::in_list;
use crate::search;
use crate::thread::{self, INSERT_ROWS, thread_id};
use crate::transaction::sealed::Sealed;
use crate::{Areas, StoreError, Write};

const INSERT: &str = include_str!("../../sql/message/insert.sql");
const ADDRESS_INSERT: &str = include_str!("../../sql/message/address_insert.sql");
const LABEL_INSERT: &str = include_str!("../../sql/message/label_insert.sql");
const HELD_KEYS: &str = include_str!("../../sql/message/held_keys.sql");
const REF_INSERT: &str = include_str!("../../sql/message/ref_insert.sql");
const LABEL_ADD: &str = include_str!("../../sql/message/label_add.sql");
const LABEL_REMOVE: &str = include_str!("../../sql/message/label_remove.sql");
const ATTACHMENT_INSERT: &str = include_str!("../../sql/message/attachment_insert.sql");
const REWRITE: &str = include_str!("../../sql/message/rewrite.sql");
const ADDRESSES_DELETE: &str = include_str!("../../sql/message/addresses_delete.sql");
const REFS_DELETE: &str = include_str!("../../sql/message/refs_delete.sql");
const ATTACHMENTS_DELETE: &str = include_str!("../../sql/message/attachments_delete.sql");
const RECOMPUTE_SIZE: &str = include_str!("../../sql/message/recompute_size.sql");
const SET_READ: &str = include_str!("../../sql/message/set_read.sql");
const SET_STAR: &str = include_str!("../../sql/message/set_star.sql");
const SET_REPLY_MARK: &str = include_str!("../../sql/message/set_reply_mark.sql");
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
///
/// The messages the account does not hold are written together, a few statements for the whole
/// chunk; those it holds, and a record repeating the key of an earlier one of the chunk, are
/// settled one at a time after them.
pub async fn put_all(
    write: &mut Write,
    records: &[Record],
    now: Timestamp,
) -> Result<Vec<Put>, StoreError> {
    let held = held_keys(write, records).await?;
    let fresh = fresh_flags(records, &held);
    let new: Vec<&Record> = records
        .iter()
        .zip(&fresh)
        .filter_map(|(record, fresh)| fresh.then_some(record))
        .collect();
    insert_all(write, &new, now).await?;
    let mut touched: BTreeSet<ThreadId> = new.iter().map(|record| record.thread).collect();
    let mut settled = Vec::with_capacity(records.len());
    for (record, fresh) in records.iter().zip(fresh) {
        settled.push(if fresh {
            Put::Inserted(record.id)
        } else {
            put_one(write, record, now, &mut touched).await?
        });
    }
    let touched: Vec<ThreadId> = touched.into_iter().collect();
    thread::refresh(write, &touched).await?;
    let written: Vec<MessageId> = settled
        .iter()
        .filter_map(|put| match put {
            Put::Inserted(id) | Put::Filled(id) => Some(*id),
            Put::Held(_) => None,
        })
        .collect();
    search::index(write, &written).await?;
    Ok(settled)
}

/// For each record, whether it is to be written: its account holds no message under its key and
/// no earlier record of the chunk has the same key.
fn fresh_flags(records: &[Record], held: &HashSet<(AccountId, MessageKey)>) -> Vec<bool> {
    records
        .iter()
        .scan(HashSet::new(), |seen, record| {
            let key = (&record.account, &record.key);
            let is_new =
                !held.contains(&(record.account.clone(), record.key.clone())) && seen.insert(key);
            Some(is_new)
        })
        .collect()
}

/// The three columns a message can be keyed by, each with the code that reads a key of it out of
/// a record and the binding of it to a statement.
#[derive(Debug, Clone, Copy)]
enum KeyColumn {
    Rfc,
    Gmail,
    Synthetic,
}

impl KeyColumn {
    const ALL: [Self; 3] = [Self::Rfc, Self::Gmail, Self::Synthetic];

    const fn name(self) -> &'static str {
        match self {
            Self::Rfc => "key_rfc",
            Self::Gmail => "key_gmail",
            Self::Synthetic => "key_synthetic",
        }
    }

    /// The values `keys` have in this column; a key of another kind has none.
    fn values(self, keys: &[&MessageKey]) -> Vec<Value> {
        keys.iter()
            .filter_map(|key| {
                let (rfc, gmail, synthetic) = codec::key_columns(key);
                match self {
                    Self::Rfc => rfc.map(Value::Text),
                    Self::Gmail => gmail.map(Value::Int),
                    Self::Synthetic => synthetic.map(Value::Bytes),
                }
            })
            .collect()
    }
}

/// A value of a key column.
#[derive(Debug, Clone)]
enum Value {
    Text(String),
    Int(i64),
    Bytes(Vec<u8>),
}

impl in_list::Key for Value {
    fn bind(&self, list: &mut Separated<'_, Sqlite, &'static str>) {
        match self {
            Self::Text(text) => list.push_bind(text.clone()),
            Self::Int(int) => list.push_bind(*int),
            Self::Bytes(bytes) => list.push_bind(bytes.clone()),
        };
    }
}

/// The keys of `records` that their account already holds a message under, a query for each
/// account and kind of key and each [`in_list::IN_LIST`] of keys.
async fn held_keys(
    write: &mut Write,
    records: &[Record],
) -> Result<HashSet<(AccountId, MessageKey)>, StoreError> {
    let by_account: BTreeMap<&AccountId, Vec<&MessageKey>> =
        records.iter().fold(BTreeMap::new(), |mut grouped, record| {
            grouped
                .entry(&record.account)
                .or_default()
                .push(&record.key);
            grouped
        });
    let mut held = HashSet::new();
    for (account, keys) in by_account {
        for column in KeyColumn::ALL {
            let rows = held_rows(write, account, column, &column.values(&keys)).await?;
            held.extend(rows.into_iter().map(|key| (account.clone(), key)));
        }
    }
    Ok(held)
}

/// The keys among `values` of `column` that `account` holds a message under.
async fn held_rows(
    write: &mut Write,
    account: &AccountId,
    column: KeyColumn,
    values: &[Value],
) -> Result<Vec<MessageKey>, StoreError> {
    in_list::rows_by(write, values, |chunk| {
        let mut query = QueryBuilder::<Sqlite>::new(HELD_KEYS);
        query.push_bind(account.as_str().to_owned());
        query.push(format!(" AND {} IN (", column.name()));
        in_list::push_keys(&mut query, chunk, ")");
        query
    })
    .await?
    .iter()
    .map(|row| {
        codec::key_from(
            row.try_get("key_rfc")?,
            row.try_get("key_gmail")?,
            row.try_get("key_synthetic")?,
        )
        .map_err(unreadable("message key"))
    })
    .collect()
}

async fn put_one(
    write: &mut Write,
    record: &Record,
    now: Timestamp,
    touched: &mut BTreeSet<ThreadId>,
) -> Result<Put, StoreError> {
    let Some(held) = held_by_key(write, &record.account, &record.key).await? else {
        insert_all(write, &[record], now).await?;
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

/// A row of `message_address`: message, kind, position, name, email.
pub(super) type AddressRow = (Vec<u8>, &'static str, i64, Option<String>, String);

/// The address rows of one message, header by header and in order within each.
pub(super) fn address_rows((id, record): &(Vec<u8>, &Record)) -> Vec<AddressRow> {
    [
        (AddressKind::ReplyTo, &record.reply_to),
        (AddressKind::To, &record.to),
        (AddressKind::Cc, &record.cc),
        (AddressKind::Bcc, &record.bcc),
    ]
    .into_iter()
    .flat_map(|(kind, list)| {
        list.iter().enumerate().map(move |(position, address)| {
            (
                id.clone(),
                kind.word(),
                codec::int_of(position as u64),
                address.name.clone(),
                address.email.as_str().to_owned(),
            )
        })
    })
    .collect()
}

/// What a message's size is when it is written: its text and its parts, which is what
/// `RECOMPUTE_SIZE` finds with no size from the server.
fn stored_size(record: &Record) -> i64 {
    let text = record.body.text().map_or(0, str::len);
    record
        .parts
        .iter()
        .fold(codec::int_of(text as u64), |sum, part| {
            sum.saturating_add(codec::int_of(part.size))
        })
}

/// Writes messages the account does not hold, each with its addresses, references, labels and
/// parts: one statement for their threads and one for each [`INSERT_ROWS`] of their messages and
/// of each kind of row beside them, threads first and children last, as the keys require.
async fn insert_all(
    write: &mut Write,
    records: &[&Record],
    now: Timestamp,
) -> Result<(), StoreError> {
    if records.is_empty() {
        return Ok(());
    }
    thread::ensure_all(write, records).await?;
    let stored_at = codec::millis(now);
    for rows in records.chunks(INSERT_ROWS) {
        let mut query = QueryBuilder::<Sqlite>::new(INSERT);
        query.push_values(rows, |mut row, record| {
            let (key_rfc, key_gmail, key_synthetic) = codec::key_columns(&record.key);
            let (from_name, from_email) = codec::sender_columns(record.from.as_ref());
            let binned =
                matches!(record.role, MailboxRole::Trash | MailboxRole::Spam).then_some(stored_at);
            row.push_bind(codec::id_blob(record.id.as_uuid()))
                .push_bind(record.account.as_str().to_owned())
                .push_bind(codec::id_blob(record.thread.as_uuid()))
                .push_bind(key_rfc)
                .push_bind(key_gmail)
                .push_bind(key_synthetic)
                .push_bind(
                    record
                        .rfc_message_id
                        .as_ref()
                        .map(|id| id.as_str().to_owned()),
                )
                .push_bind(record.in_reply_to.as_ref().map(|id| id.as_str().to_owned()))
                .push_bind(codec::millis(record.date))
                .push_bind(record.subject.clone())
                .push_bind(from_name)
                .push_bind(from_email)
                .push_bind(codec::is_read(record.read))
                .push_bind(codec::is_starred(record.star))
                .push_bind(record.flag.word())
                .push_bind(codec::reply_marks_bits(record.marks))
                .push_bind(record.role.word())
                .push_bind(record.body.raw().as_ref().map(codec::hash_blob))
                .push_bind(record.body.text().map(str::to_owned))
                .push_bind(stored_size(record))
                .push("NULL")
                .push_bind(stored_at)
                .push_bind(binned);
        });
        query.build().execute(write.connection()).await?;
    }

    let keyed: Vec<(Vec<u8>, &Record)> = records
        .iter()
        .map(|record| (codec::id_blob(record.id.as_uuid()), *record))
        .collect();
    let labels: Vec<(Vec<u8>, Vec<u8>)> = keyed
        .iter()
        .flat_map(|(id, record)| {
            record
                .labels
                .iter()
                .map(|label| (id.clone(), codec::id_blob(label.as_uuid())))
        })
        .collect();
    insert_addresses(write, &keyed).await?;
    insert_references(write, &keyed).await?;
    for rows in labels.chunks(INSERT_ROWS) {
        let mut query = QueryBuilder::<Sqlite>::new(LABEL_INSERT);
        query.push_values(rows, |mut row, (id, label)| {
            row.push_bind(id.clone()).push_bind(label.clone());
        });
        query.build().execute(write.connection()).await?;
    }
    let parts: Vec<(&[u8], &[Part])> = keyed
        .iter()
        .map(|(id, record)| (id.as_slice(), record.parts.as_slice()))
        .collect();
    insert_parts(write, &parts).await?;
    for record in records {
        write.touch_thread(record.thread);
    }
    Ok(())
}

/// Writes the address rows of messages, each beside the key of the message it is of.
async fn insert_addresses(
    write: &mut Write,
    keyed: &[(Vec<u8>, &Record)],
) -> Result<(), StoreError> {
    let addresses: Vec<AddressRow> = keyed.iter().flat_map(address_rows).collect();
    for rows in addresses.chunks(INSERT_ROWS) {
        let mut query = QueryBuilder::<Sqlite>::new(ADDRESS_INSERT);
        query.push_values(rows, |mut row, (id, kind, position, name, email)| {
            row.push_bind(id.clone())
                .push_bind(*kind)
                .push_bind(*position)
                .push_bind(name.clone())
                .push_bind(email.clone());
        });
        query.build().execute(write.connection()).await?;
    }
    Ok(())
}

/// Writes the `References` rows of messages, each beside the key of the message it is of.
async fn insert_references(
    write: &mut Write,
    keyed: &[(Vec<u8>, &Record)],
) -> Result<(), StoreError> {
    let references: Vec<(Vec<u8>, i64, String)> = keyed
        .iter()
        .flat_map(|(id, record)| {
            record
                .references
                .iter()
                .enumerate()
                .map(|(position, reference)| {
                    (
                        id.clone(),
                        codec::int_of(position as u64),
                        reference.as_str().to_owned(),
                    )
                })
        })
        .collect();
    for rows in references.chunks(INSERT_ROWS) {
        let mut query = QueryBuilder::<Sqlite>::new(REF_INSERT);
        query.push_values(rows, |mut row, (id, position, reference)| {
            row.push_bind(id.clone())
                .push_bind(*position)
                .push_bind(reference.clone());
        });
        query.build().execute(write.connection()).await?;
    }
    Ok(())
}

/// Writes the parts of messages, each beside the key of the message it is a part of, in the
/// order they are given.
async fn insert_parts(write: &mut Write, parts: &[(&[u8], &[Part])]) -> Result<(), StoreError> {
    let rows: Vec<(Vec<u8>, i64, &Part)> = parts
        .iter()
        .flat_map(|(message, parts)| {
            parts
                .iter()
                .enumerate()
                .map(|(position, part)| (message.to_vec(), codec::int_of(position as u64), part))
        })
        .collect();
    for chunk in rows.chunks(INSERT_ROWS) {
        let mut query = QueryBuilder::<Sqlite>::new(ATTACHMENT_INSERT);
        query.push_values(chunk, |mut row, (message, position, part)| {
            let (blob, in_raw, remote) = match &part.content {
                Content::Held(hash) => (Some(codec::hash_blob(hash)), None, None),
                Content::InRaw(index) => (None, Some(i64::from(*index)), None),
                Content::Remote(section) => (None, None, Some(section.as_str().to_owned())),
            };
            let (embedded, content_id) = match &part.inline {
                mail_domain::Inline::Attached => (false, None),
                mail_domain::Inline::Embedded { cid } => (true, Some(cid.as_str().to_owned())),
            };
            row.push_bind(message.clone())
                .push_bind(*position)
                .push_bind(part.name.clone())
                .push_bind(part.mime.clone())
                .push_bind(codec::int_of(part.size))
                .push_bind(content_id)
                .push_bind(embedded)
                .push_bind(blob)
                .push_bind(in_raw)
                .push_bind(remote);
        });
        query.build().execute(write.connection()).await?;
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

/// Puts each reply mark on its message or takes it off. The messages that changed; each thread
/// of them is refreshed once.
pub async fn set_reply_marks(
    write: &mut Write,
    marks: &[(MessageId, ReplyMark, Membership)],
) -> Result<Vec<MessageId>, StoreError> {
    let mut changed = Vec::new();
    for (id, mark, membership) in marks {
        let bit = codec::reply_marks_bits(ReplyMarks::empty().with(*mark));
        let set = codec::reply_marks_bits(ReplyMarks::empty().set(*mark, *membership));
        changed.extend(
            each(write, &[*id], |id| {
                sqlx::query(SET_REPLY_MARK).bind(id).bind(bit).bind(set)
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
    search::forget_parts(write, &[id]).await?;
    sqlx::query(ATTACHMENTS_DELETE)
        .bind(&key)
        .execute(write.connection())
        .await?;
    insert_parts(write, &[(key.as_slice(), parts)]).await?;
    sqlx::query(RECOMPUTE_SIZE)
        .bind(&key)
        .execute(write.connection())
        .await?;
    thread_id(&row.try_get::<Vec<u8>, _>("thread")?)
}

/// Rewrites a held message's headers, addresses, references and parts from `record`, which is
/// found by its id: its subject, sender, `Message-ID`, `In-Reply-To`, date, recipients and
/// parts, and its text and bytes when the record carries them whole. Its size is made again,
/// its thread refreshed and its search index made again.
///
/// What the person decided stays as it is: the message's read state, star, flag colour, labels,
/// role and thread, and the addresses it has on the server. [`StoreError::NotFound`] when there
/// is no such message.
pub async fn rewrite(write: &mut Write, record: &Record) -> Result<(), StoreError> {
    let key = codec::id_blob(record.id.as_uuid());
    let (from_name, from_email) = codec::sender_columns(record.from.as_ref());
    let (raw, text) = match &record.body {
        Body::Headers => (None, None),
        Body::Whole { raw, text } => (Some(codec::hash_blob(raw)), text.clone()),
    };
    let row = sqlx::query(REWRITE)
        .bind(&key)
        .bind(
            record
                .rfc_message_id
                .as_ref()
                .map(|id| id.as_str().to_owned()),
        )
        .bind(record.in_reply_to.as_ref().map(|id| id.as_str().to_owned()))
        .bind(codec::millis(record.date))
        .bind(record.subject.clone())
        .bind(from_name)
        .bind(from_email)
        .bind(raw)
        .bind(text)
        .fetch_optional(write.connection())
        .await?
        .ok_or(StoreError::NotFound { what: "message" })?;
    search::forget_parts(write, &[record.id]).await?;
    for delete in [ADDRESSES_DELETE, REFS_DELETE, ATTACHMENTS_DELETE] {
        sqlx::query(delete)
            .bind(&key)
            .execute(write.connection())
            .await?;
    }
    let keyed = [(key.clone(), record)];
    insert_addresses(write, &keyed).await?;
    insert_references(write, &keyed).await?;
    insert_parts(write, &[(key.as_slice(), record.parts.as_slice())]).await?;
    sqlx::query(RECOMPUTE_SIZE)
        .bind(&key)
        .execute(write.connection())
        .await?;
    let thread = thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?;
    thread::refresh(write, &[thread]).await?;
    search::index(write, &[record.id]).await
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
    let found: Vec<(MessageId, ThreadId)> = in_list::rows(
        write,
        "SELECT id, thread FROM message WHERE id IN (",
        ids,
        ")",
    )
    .await?
    .iter()
    .map(|row| {
        Ok((
            super::message_id(&row.try_get::<Vec<u8>, _>("id")?)?,
            thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?,
        ))
    })
    .collect::<Result<_, StoreError>>()?;
    // Forgotten while they are held: the index is keyed by a row id only the message row knows.
    let held: Vec<MessageId> = found.iter().map(|(id, _)| *id).collect();
    search::forget(write, &held).await?;
    in_list::execute(write, "DELETE FROM message WHERE id IN (", ids, ")").await?;
    settle(write, found).await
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
