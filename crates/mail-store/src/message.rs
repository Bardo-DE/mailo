//! Messages: the tables `message`, `message_address`, `message_ref`, `message_label` and
//! `attachment`.
//!
//! A message is written whole ([`put`]) and its parts change by their own functions. Every
//! function that changes what a thread's row aggregates (a flag, a role, a size, a label, the
//! messages themselves) recomputes the rows of the threads it touched in the same transaction,
//! once for each ([`crate::thread::refresh`]); the caller does nothing to keep them.
//!
//! Search: `message_fts` is the search module's, and it is not written here. Indexing is called
//! after [`put`] and [`put_all`] (for each [`Put::Inserted`] and [`Put::Filled`]) and after
//! [`set_body`]; forgetting is called by [`delete`] before it removes the messages it says went.

use std::collections::{HashMap, HashSet};

use jiff::Timestamp;
use mail_domain::{
    AccountId, Address, Attendance, BlobHash, Hue, Inline, InviteAnswer, LabelId, MailboxRole,
    MessageId, MessageKey, ReadState, ReceiptAnswer, ReplyMarks, RfcMessageId, Section, Star,
    ThreadId,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, AddressKind, Word, unreadable};
use crate::in_list;
use crate::{Reads, StoreError};

mod convert;
#[cfg(test)]
mod convert_tests;
mod list;
mod lookup;
mod mailing_list;
mod report;
mod reread;
#[cfg(test)]
mod tests;
mod write;

pub use list::{MessageOrder, MessageRow, page};
pub use lookup::{
    Binned, Offline, RemotePart, Sender, ThreadsKnown, binned, by_key, by_rfc_id, found_in, heard,
    holds, ids_of_thread, offline, remote_parts_in, senders, thread_by_rfc_id, threads_known,
    unfetched, unfetched_in_threads,
};
pub use mailing_list::{set_via, via_of, via_unread};
pub use report::{reported, set_report};
pub use reread::{reread, reread_done, to_reread};
pub use write::{
    answer_invite, answer_receipt, change_labels, delete, erase_soon, hold_part, hold_server_sizes,
    mark_contacts_counted, mark_found, put, put_all, rewrite, set_body, set_flag, set_read,
    set_reply_marks, set_role, set_star, sync_flags,
};

const COLUMNS: &str = include_str!("../sql/message/columns.sql");
const GET: &str = concat!(include_str!("../sql/message/columns.sql"), "WHERE id = ?");
const OF_THREAD: &str = include_str!("../sql/message/of_thread.sql");
const ADDRESSES_OF: &str = include_str!("../sql/message/addresses_of.sql");
const ADDRESSES_IN: &str = include_str!("../sql/message/addresses_in.sql");
const REFS_IN: &str = include_str!("../sql/message/refs_in.sql");
const LABELS_IN: &str = include_str!("../sql/message/labels_in.sql");
const ATTACHMENTS_IN: &str = include_str!("../sql/message/attachments_in.sql");
const ADDRESSES_IN_THREAD: &str = include_str!("../sql/message/addresses_in_thread.sql");
const REFS_OF: &str = include_str!("../sql/message/refs_of.sql");
const REFS_IN_THREAD: &str = include_str!("../sql/message/refs_in_thread.sql");
const LABELS_OF: &str = include_str!("../sql/message/labels_of.sql");
const LABELS_IN_THREAD: &str = include_str!("../sql/message/labels_in_thread.sql");
const ATTACHMENTS_OF: &str = include_str!("../sql/message/attachments_of.sql");
const ATTACHMENTS_IN_THREAD: &str = include_str!("../sql/message/attachments_in_thread.sql");
const THREAD_OF: &str = include_str!("../sql/message/thread_of.sql");
const ACCOUNT_OF: &str = include_str!("../sql/message/account_of.sql");
const RECEIPT_GET: &str = include_str!("../sql/message/receipt_get.sql");
const INVITE_GET: &str = include_str!("../sql/message/invite_get.sql");
const CONTACTS_COUNTED_GET: &str = include_str!("../sql/message/contacts_counted_get.sql");

/// A message as the store keeps it, and as it is written: everything about it but what the store
/// itself decides (its size, when it was first stored).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: MessageId,
    pub thread: ThreadId,
    pub account: AccountId,
    /// What tells this message from every other of the account: exactly one kind.
    pub key: MessageKey,
    /// Its own `Message-ID`, when the sender gave one.
    pub rfc_message_id: Option<RfcMessageId>,
    pub in_reply_to: Option<RfcMessageId>,
    /// The `References` header, oldest first.
    pub references: Vec<RfcMessageId>,
    pub date: Timestamp,
    pub subject: String,
    /// Who sent it, if it names a sender.
    pub from: Option<Address>,
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub read: ReadState,
    pub star: Star,
    /// The flag's colour, which means something only while the message is starred.
    pub flag: Hue,
    pub marks: ReplyMarks,
    pub role: MailboxRole,
    /// The labels on it, which must exist.
    pub labels: Vec<LabelId>,
    pub body: Body,
    /// The parts that are files, in order.
    pub parts: Vec<Part>,
}

/// What of a message has been fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// Its headers only.
    Headers,
    /// The whole of it: its bytes, which must be in the blob table, and the plain text made of
    /// them.
    Whole { raw: BlobHash, text: Option<String> },
}

impl Body {
    /// The blob of the whole message, while there is one.
    pub fn raw(&self) -> Option<BlobHash> {
        match self {
            Body::Headers => None,
            Body::Whole { raw, .. } => Some(*raw),
        }
    }

    /// The plain text, while there is some.
    pub fn text(&self) -> Option<&str> {
        match self {
            Body::Headers => None,
            Body::Whole { text, .. } => text.as_deref(),
        }
    }
}

/// One part of a message that is a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: Option<String>,
    /// The declared media type, as written.
    pub mime: String,
    /// Decoded bytes when held; the server's figure for a part still on it.
    pub size: u64,
    /// Whether it is offered as a download or embedded by `cid:` in the body.
    pub inline: Inline,
    pub content: Content,
}

/// Where the bytes of a part are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// In a blob of its own.
    Held(BlobHash),
    /// Inside the message's raw bytes, as the `index`th part there.
    InRaw(u32),
    /// Still on the server, as this section of the message.
    Remote(Section),
}

/// A message read back: what was written, and what the store keeps beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub record: Record,
    /// The bytes of its text and of each of its parts, or what the server said it was, whichever
    /// is larger.
    pub size: u64,
    /// What the server said the whole message is, if it did.
    pub server_size: Option<u64>,
    /// When this computer first stored it.
    pub stored_at: Timestamp,
}

/// What [`put`] did with a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Put {
    /// A message the account did not hold: written.
    Inserted(MessageId),
    /// A message held by its headers, which arrived whole: its body and parts are filled in.
    Filled(MessageId),
    /// A message already held, as it was or moved into the inbox from a folder. Its id is the
    /// held one, not the one the record carried.
    Held(MessageId),
}

impl Put {
    /// The id the account holds the message under.
    pub fn id(self) -> MessageId {
        match self {
            Put::Inserted(id) | Put::Filled(id) | Put::Held(id) => id,
        }
    }
}

/// The message with this id, if there is one.
pub async fn get(reads: &mut impl Reads, id: MessageId) -> Result<Option<Stored>, StoreError> {
    let key = codec::id_blob(id.as_uuid());
    let Some(row) = sqlx::query(GET)
        .bind(&key)
        .fetch_optional(reads.connection())
        .await?
    else {
        return Ok(None);
    };
    let mut children = Children::default();
    children.addresses(
        sqlx::query(ADDRESSES_OF)
            .bind(&key)
            .fetch_all(reads.connection())
            .await?,
    )?;
    children.refs(
        sqlx::query(REFS_OF)
            .bind(&key)
            .fetch_all(reads.connection())
            .await?,
    )?;
    children.labels(
        sqlx::query(LABELS_OF)
            .bind(&key)
            .fetch_all(reads.connection())
            .await?,
    )?;
    children.parts(
        sqlx::query(ATTACHMENTS_OF)
            .bind(&key)
            .fetch_all(reads.connection())
            .await?,
    )?;
    stored_of(&row, &mut children).map(Some)
}

/// The messages with these ids, in the order asked; an id that names no message is left out, and
/// one named twice is read once, at its first place.
pub async fn get_many(
    reads: &mut impl Reads,
    ids: &[MessageId],
) -> Result<Vec<Stored>, StoreError> {
    let mut seen = HashSet::new();
    let unique: Vec<MessageId> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
    let rows = in_list::rows(reads, &format!("{COLUMNS} WHERE id IN ("), &unique, ")").await?;
    let mut children = Children::default();
    children.addresses(
        in_list::rows(
            reads,
            ADDRESSES_IN,
            &unique,
            ") ORDER BY message, kind, position",
        )
        .await?,
    )?;
    children.refs(in_list::rows(reads, REFS_IN, &unique, ") ORDER BY message, position").await?)?;
    children
        .labels(in_list::rows(reads, LABELS_IN, &unique, ") ORDER BY message, label").await?)?;
    children.parts(
        in_list::rows(
            reads,
            ATTACHMENTS_IN,
            &unique,
            ") ORDER BY message, position",
        )
        .await?,
    )?;
    let mut found: HashMap<MessageId, Stored> = rows
        .iter()
        .map(|row| stored_of(row, &mut children).map(|stored| (stored.record.id, stored)))
        .collect::<Result<_, _>>()?;
    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

/// The messages of a thread, oldest first, ties by id: the order a thread is read in and
/// aggregated in.
pub async fn of_thread(
    reads: &mut impl Reads,
    thread: ThreadId,
) -> Result<Vec<Stored>, StoreError> {
    let key = codec::id_blob(thread.as_uuid());
    let rows = sqlx::query(OF_THREAD)
        .bind(&key)
        .fetch_all(reads.connection())
        .await?;
    let mut children = Children::default();
    children.addresses(
        sqlx::query(ADDRESSES_IN_THREAD)
            .bind(&key)
            .fetch_all(reads.connection())
            .await?,
    )?;
    children.refs(
        sqlx::query(REFS_IN_THREAD)
            .bind(&key)
            .fetch_all(reads.connection())
            .await?,
    )?;
    children.labels(
        sqlx::query(LABELS_IN_THREAD)
            .bind(&key)
            .fetch_all(reads.connection())
            .await?,
    )?;
    children.parts(
        sqlx::query(ATTACHMENTS_IN_THREAD)
            .bind(&key)
            .fetch_all(reads.connection())
            .await?,
    )?;
    rows.iter()
        .map(|row| stored_of(row, &mut children))
        .collect()
}

/// The thread a message is in, if it is held.
pub async fn thread_of(
    reads: &mut impl Reads,
    id: MessageId,
) -> Result<Option<ThreadId>, StoreError> {
    let row = sqlx::query(THREAD_OF)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| crate::thread::thread_id(&row.try_get::<Vec<u8>, _>("thread")?))
        .transpose()
}

/// The account a message is of, if it is held.
pub(crate) async fn account_of(
    reads: &mut impl Reads,
    id: MessageId,
) -> Result<Option<AccountId>, StoreError> {
    let row = sqlx::query(ACCOUNT_OF)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| {
        codec::account_from(&row.try_get::<String, _>("account")?).map_err(unreadable("message"))
    })
    .transpose()
}

/// What the person answered a message's read-receipt request, if they have.
pub async fn receipt_answer(
    reads: &mut impl Reads,
    id: MessageId,
) -> Result<Option<ReceiptAnswer>, StoreError> {
    let row = sqlx::query(RECEIPT_GET)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.and_then(|row| {
        row.try_get::<Option<String>, _>("receipt_answer")
            .transpose()
    })
    .transpose()?
    .map(|word| ReceiptAnswer::from_word(&word))
    .transpose()
    .map_err(unreadable("receipt answer"))
}

/// What the person answered a calendar invitation in a message, if they have.
pub async fn invite_answer(
    reads: &mut impl Reads,
    id: MessageId,
) -> Result<Option<InviteAnswer>, StoreError> {
    let Some(row) = sqlx::query(INVITE_GET)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?
    else {
        return Ok(None);
    };
    let Some(word) = row.try_get::<Option<String>, _>("invite_answer")? else {
        return Ok(None);
    };
    let what = "invite answer";
    Ok(Some(InviteAnswer {
        message: id,
        attendance: Attendance::from_word(&word).map_err(unreadable(what))?,
        sequence: u32::try_from(
            row.try_get::<Option<i64>, _>("invite_sequence")?
                .unwrap_or(0),
        )
        .map_err(|_| {
            unreadable(what)(codec::DecodeError::Word {
                kind: "sequence",
                word: "out of range".to_owned(),
            })
        })?,
        comment: row.try_get("invite_comment")?,
        answered_at: codec::instant_from(row.try_get::<Option<i64>, _>("invite_at")?.unwrap_or(0))
            .map_err(unreadable(what))?,
    }))
}

/// Whether the address book has already learned from this message.
pub async fn contacts_counted(reads: &mut impl Reads, id: MessageId) -> Result<bool, StoreError> {
    let row = sqlx::query(CONTACTS_COUNTED_GET)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.map_or(Ok(false), |row| Ok(row.try_get("contacts_counted")?))
}

/// A message id read back from its bytes.
pub(crate) fn message_id(bytes: &[u8]) -> Result<MessageId, StoreError> {
    codec::id_from(bytes)
        .map(MessageId::from_uuid)
        .map_err(unreadable("message id"))
}

/// A label id read back from its bytes.
fn label_id(bytes: &[u8]) -> Result<LabelId, StoreError> {
    codec::id_from(bytes)
        .map(LabelId::from_uuid)
        .map_err(unreadable("label id"))
}

/// What hangs off the messages of one read, by message.
#[derive(Default)]
struct Children {
    addresses: HashMap<MessageId, Vec<(AddressKind, Address)>>,
    refs: HashMap<MessageId, Vec<RfcMessageId>>,
    labels: HashMap<MessageId, Vec<LabelId>>,
    parts: HashMap<MessageId, Vec<Part>>,
}

impl Children {
    fn addresses(&mut self, rows: Vec<SqliteRow>) -> Result<(), StoreError> {
        for row in rows {
            let message = message_id(&row.try_get::<Vec<u8>, _>("message")?)?;
            let kind = AddressKind::from_word(&row.try_get::<String, _>("kind")?)
                .map_err(unreadable("address kind"))?;
            let address =
                codec::address_from(row.try_get("name")?, &row.try_get::<String, _>("email")?)
                    .map_err(unreadable("message address"))?;
            self.addresses
                .entry(message)
                .or_default()
                .push((kind, address));
        }
        Ok(())
    }

    fn refs(&mut self, rows: Vec<SqliteRow>) -> Result<(), StoreError> {
        for row in rows {
            let message = message_id(&row.try_get::<Vec<u8>, _>("message")?)?;
            let id = codec::rfc_from(&row.try_get::<String, _>("rfc_id")?)
                .map_err(unreadable("message reference"))?;
            self.refs.entry(message).or_default().push(id);
        }
        Ok(())
    }

    fn labels(&mut self, rows: Vec<SqliteRow>) -> Result<(), StoreError> {
        for row in rows {
            let message = message_id(&row.try_get::<Vec<u8>, _>("message")?)?;
            let label = label_id(&row.try_get::<Vec<u8>, _>("label")?)?;
            self.labels.entry(message).or_default().push(label);
        }
        Ok(())
    }

    fn parts(&mut self, rows: Vec<SqliteRow>) -> Result<(), StoreError> {
        for row in rows {
            let message = message_id(&row.try_get::<Vec<u8>, _>("message")?)?;
            self.parts.entry(message).or_default().push(part_of(&row)?);
        }
        Ok(())
    }
}

fn part_of(row: &SqliteRow) -> Result<Part, StoreError> {
    let what = "attachment";
    let content = match (
        row.try_get::<Option<Vec<u8>>, _>("blob")?,
        row.try_get::<Option<i64>, _>("part_in_raw")?,
        row.try_get::<Option<String>, _>("remote_section")?,
    ) {
        (Some(hash), None, None) => {
            Content::Held(codec::hash_from(&hash).map_err(unreadable(what))?)
        }
        (None, Some(index), None) => Content::InRaw(u32::try_from(index).map_err(|_| {
            unreadable(what)(codec::DecodeError::Word {
                kind: "part index",
                word: index.to_string(),
            })
        })?),
        (None, None, Some(section)) => {
            Content::Remote(codec::section_from(&section).map_err(unreadable(what))?)
        }
        _ => {
            return Err(unreadable(what)(codec::DecodeError::Word {
                kind: "part content",
                word: "not exactly one of the three".to_owned(),
            }));
        }
    };
    let inline = if row.try_get::<bool, _>("inline")? {
        let cid = row
            .try_get::<Option<String>, _>("content_id")?
            .and_then(|text| mail_domain::ContentId::parse(&text))
            .ok_or_else(|| {
                unreadable(what)(codec::DecodeError::Word {
                    kind: "content id",
                    word: "an embedded part without one".to_owned(),
                })
            })?;
        Inline::Embedded { cid }
    } else {
        Inline::Attached
    };
    Ok(Part {
        name: row.try_get("name")?,
        mime: row.try_get("mime")?,
        size: codec::count_of(row.try_get("size")?).map_err(unreadable(what))?,
        inline,
        content,
    })
}

/// A message from a row of [`GET`], with what hangs off it taken from `children`.
fn stored_of(row: &SqliteRow, children: &mut Children) -> Result<Stored, StoreError> {
    let what = "message";
    let id = message_id(&row.try_get::<Vec<u8>, _>("id")?)?;
    let mut reply_to = Vec::new();
    let mut to = Vec::new();
    let mut cc = Vec::new();
    let mut bcc = Vec::new();
    for (kind, address) in children.addresses.remove(&id).unwrap_or_default() {
        match kind {
            AddressKind::To => to.push(address),
            AddressKind::Cc => cc.push(address),
            AddressKind::Bcc => bcc.push(address),
            AddressKind::ReplyTo => reply_to.push(address),
        }
    }
    let rfc = |column: &str| -> Result<Option<RfcMessageId>, StoreError> {
        row.try_get::<Option<String>, _>(column)?
            .map(|text| codec::rfc_from(&text))
            .transpose()
            .map_err(unreadable(what))
    };
    let body = match row.try_get::<Option<Vec<u8>>, _>("raw")? {
        None => Body::Headers,
        Some(hash) => Body::Whole {
            raw: codec::hash_from(&hash).map_err(unreadable(what))?,
            text: row.try_get("body_text")?,
        },
    };
    let record = Record {
        id,
        thread: crate::thread::thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?,
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(what))?,
        key: codec::key_from(
            row.try_get("key_rfc")?,
            row.try_get("key_gmail")?,
            row.try_get("key_synthetic")?,
        )
        .map_err(unreadable(what))?,
        rfc_message_id: rfc("rfc_message_id")?,
        in_reply_to: rfc("in_reply_to")?,
        references: children.refs.remove(&id).unwrap_or_default(),
        date: codec::instant_from(row.try_get("date")?).map_err(unreadable(what))?,
        subject: row.try_get("subject")?,
        from: codec::sender_from(row.try_get("from_name")?, row.try_get("from_email")?)
            .map_err(unreadable(what))?,
        reply_to,
        to,
        cc,
        bcc,
        read: codec::read_of(row.try_get("read")?),
        star: codec::star_of(row.try_get("starred")?),
        flag: Hue::from_word(&row.try_get::<String, _>("flag_hue")?).map_err(unreadable(what))?,
        marks: codec::reply_marks_of(row.try_get("reply_marks")?),
        role: MailboxRole::from_word(&row.try_get::<String, _>("role")?)
            .map_err(unreadable(what))?,
        labels: children.labels.remove(&id).unwrap_or_default(),
        body,
        parts: children.parts.remove(&id).unwrap_or_default(),
    };
    Ok(Stored {
        record,
        size: codec::count_of(row.try_get("size")?).map_err(unreadable(what))?,
        server_size: row
            .try_get::<Option<i64>, _>("server_size")?
            .map(codec::count_of)
            .transpose()
            .map_err(unreadable(what))?,
        stored_at: codec::instant_from(row.try_get("stored_at")?).map_err(unreadable(what))?,
    })
}
