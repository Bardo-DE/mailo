//! What a server refused for good: the table `not_done`, a row for each change asked of it that did
//! not happen and was undone here. Written with the undo ([`crate::outbox::settle`]) and kept until
//! the person puts it away.

use jiff::Timestamp;
use mail_domain::{AccountId, Keyword, ProtoOp, ReadState};
use sqlx::Row;

use crate::codec::{self, unreadable};
use crate::outbox::Entry;
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const INSERT: &str = include_str!("../sql/not_done/insert.sql");
const LIST: &str = include_str!("../sql/not_done/list.sql");
const REMOVE: &str = include_str!("../sql/not_done/remove.sql");

/// A change that did not happen on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotDone {
    pub id: NotDoneId,
    pub account: AccountId,
    /// The subject of the first message it was about, while that is held.
    pub subject: Option<String>,
    /// What the server said, or why it could not be asked.
    pub why: String,
    pub at: Timestamp,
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
        .map(|row| {
            Ok(NotDone {
                id: NotDoneId(row.try_get("id")?),
                account: codec::account_from(row.try_get("account")?)
                    .map_err(unreadable("the account of a refused change"))?,
                subject: row.try_get("subject")?,
                why: row.try_get("why")?,
                at: codec::instant_from(row.try_get("at")?)
                    .map_err(unreadable("when a change was refused"))?,
            })
        })
        .collect()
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

/// Keeps that `entry` was given up, for `why`, when its change is one the person would miss.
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
    sqlx::query(INSERT)
        .bind(entry.account.as_str())
        .bind(
            entry
                .messages
                .first()
                .map(|message| codec::id_blob(message.as_uuid())),
        )
        .bind(why)
        .bind(codec::millis(now))
        .execute(write.connection())
        .await?;
    write.touch(Areas::OUTBOX);
    Ok(())
}
