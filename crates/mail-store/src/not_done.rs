//! What did not happen and the person would otherwise never know of: the table `not_done`, a row
//! for each change a server refused for good (written with its undo, [`crate::outbox::settle`]),
//! the forwards or replies of rules not made for one reason, and each folder with messages that could not
//! be read. Kept until the person puts it away.

use jiff::Timestamp;
use mail_domain::{AccountId, Keyword, MessageId, Missed, ProtoOp, ReadState};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, unreadable};
use crate::outbox::Entry;
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const INSERT: &str = include_str!("../sql/not_done/insert.sql");
const AUTOMATIC: &str = include_str!("../sql/not_done/automatic.sql");
const LIST: &str = include_str!("../sql/not_done/list.sql");
const REMOVE: &str = include_str!("../sql/not_done/remove.sql");
const UNREADABLE: &str = include_str!("../sql/not_done/unreadable.sql");

/// Something that did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotDone {
    pub id: NotDoneId,
    pub account: AccountId,
    /// The subject of the message it was about. A refused change knows it only while the message
    /// is held.
    pub subject: Option<String>,
    /// What the server said, or why it was not done. Empty for messages that could not be read.
    pub why: String,
    pub at: Timestamp,
    pub kind: Missed,
}

/// What a rule sends on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Automatic {
    Forward,
    Reply,
}

/// Which row of what was not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NotDoneId(i64);

/// Every one kept, newest first.
pub async fn list(reads: &mut impl Reads) -> Result<Vec<NotDone>, StoreError> {
    sqlx::query(LIST)
        .fetch_all(reads.connection())
        .await?
        .iter()
        .map(row_of)
        .collect()
}

fn row_of(row: &SqliteRow) -> Result<NotDone, StoreError> {
    let word: String = row.try_get("kind")?;
    // A count is never negative.
    let count = u64::try_from(row.try_get::<i64, _>("count")?).unwrap_or(0);
    let kind = match word.as_str() {
        "change" => Missed::Change,
        "sent_copy" => Missed::SentCopy,
        "forward" => Missed::Forward { count },
        "reply" => Missed::Reply { count },
        "unreadable" => Missed::Unreadable {
            folder: row
                .try_get::<Option<String>, _>("folder")?
                // The column is filled for every row of this kind.
                .unwrap_or_default(),
            count,
        },
        _ => {
            return Err(unreadable("what was not done")(codec::DecodeError::Word {
                kind: "not done",
                word,
            }));
        }
    };
    Ok(NotDone {
        id: NotDoneId(row.try_get("id")?),
        account: codec::account_from(row.try_get("account")?)
            .map_err(unreadable("the account of a refused change"))?,
        subject: row.try_get("subject")?,
        why: row.try_get("why")?,
        at: codec::instant_from(row.try_get("at")?)
            .map_err(unreadable("when a change was refused"))?,
        kind,
    })
}

/// Puts one away. One gone already is put away.
pub async fn remove(write: &mut Write, id: NotDoneId) -> Result<(), StoreError> {
    sqlx::query(REMOVE)
        .bind(id.0)
        .execute(write.connection())
        .await?;
    write.touch(Areas::OUTBOX);
    Ok(())
}

/// Whether `op` is a change the person made and would miss. Not a message's sending while
/// its draft is `held`, which says it itself; not a draft's copy, which the next edit puts up again; and not what mailo
/// marks by itself, that a message was read, answered, forwarded or its receipt sent.
fn missed(op: &ProtoOp, held: bool) -> bool {
    !matches!(
        op,
        ProtoOp::KeepDraft { .. }
            | ProtoOp::DropDraft { .. }
            | ProtoOp::SetKeyword {
                keyword: Keyword::MdnSent | Keyword::Answered | Keyword::Forwarded,
                ..
            }
            | ProtoOp::SetFlags {
                read: Some(ReadState::Read),
                star: None,
                ..
            }
    ) && !(held && matches!(op, ProtoOp::Submit { .. }))
}

/// Keeps that `entry` was given up, for `why`, when its change is one the person would miss. The
/// upload of a sent message's copy says so with the message's subject; keeping that copy here is
/// the caller's, in this transaction.
pub(crate) async fn keep(
    write: &mut Write,
    entry: &Entry,
    why: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    let held = match &entry.op {
        ProtoOp::Submit { draft, .. } => crate::draft::get(write, *draft).await?.is_some(),
        _ => false,
    };
    if !missed(&entry.op, held) {
        return Ok(());
    }
    let (kind, subject) = match &entry.op {
        ProtoOp::Append { raw, .. } if crate::outbox::is_sent_copy(write, entry.id).await? => {
            match crate::blob::readable(write, raw).await? {
                // Bytes that are not a message have no subject to say.
                Some(bytes) => (
                    "sent_copy",
                    mail_domain::mime::parse(&bytes)
                        // Not a message: no subject.
                        .ok()
                        .map(|parsed| parsed.subject),
                ),
                // No copy can be kept here, so none is said to be.
                None => ("change", None),
            }
        }
        _ => ("change", None),
    };
    let message = entry.messages.first().copied();
    insert(write, &entry.account, message, why, now, (kind, subject)).await
}

/// Keeps that a rule's forward or reply about `message`, called `subject`, was not made, for
/// `why`. `None` for a message that has been deleted. One row for each account, kind and reason,
/// its count growing until it is put away.
pub async fn keep_automatic(
    write: &mut Write,
    account: &AccountId,
    what: Automatic,
    (message, subject): (Option<MessageId>, &str),
    why: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    let kind = match what {
        Automatic::Forward => "forward",
        Automatic::Reply => "reply",
    };
    // A message gone since is named by its subject alone.
    let message = match message {
        Some(id) if crate::message::thread_of(write, id).await?.is_some() => Some(id),
        _ => None,
    };
    sqlx::query(AUTOMATIC)
        .bind(account.as_str())
        .bind(message.map(|message| codec::id_blob(message.as_uuid())))
        .bind(why)
        .bind(codec::millis(now))
        .bind(kind)
        .bind(subject)
        .execute(write.connection())
        .await?;
    write.touch(Areas::OUTBOX);
    Ok(())
}

/// Keeps that `count` more messages of `folder` could not be read: one row for each folder, its
/// count growing until it is put away.
pub async fn keep_unreadable(
    write: &mut Write,
    account: &AccountId,
    folder: &str,
    count: usize,
    now: Timestamp,
) -> Result<(), StoreError> {
    if count == 0 {
        return Ok(());
    }
    sqlx::query(UNREADABLE)
        .bind(account.as_str())
        .bind(codec::millis(now))
        .bind(folder)
        // More than a column holds is as many as it holds.
        .bind(i64::try_from(count).unwrap_or(i64::MAX))
        .execute(write.connection())
        .await?;
    write.touch(Areas::OUTBOX);
    Ok(())
}

async fn insert(
    write: &mut Write,
    account: &AccountId,
    message: Option<MessageId>,
    why: &str,
    now: Timestamp,
    (kind, subject): (&str, Option<String>),
) -> Result<(), StoreError> {
    sqlx::query(INSERT)
        .bind(account.as_str())
        .bind(message.map(|message| codec::id_blob(message.as_uuid())))
        .bind(why)
        .bind(codec::millis(now))
        .bind(kind)
        .bind(subject)
        .execute(write.connection())
        .await?;
    write.touch(Areas::OUTBOX);
    Ok(())
}
