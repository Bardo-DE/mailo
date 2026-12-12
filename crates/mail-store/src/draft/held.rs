//! The reminder a composer asks for, held until its message leaves. It is keyed by the draft but
//! outlives it: by the time the message has left the draft is gone.

use jiff::Timestamp;
use mail_domain::{AccountId, DraftId, RfcMessageId, ThreadId};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const PUT: &str = include_str!("../../sql/draft/held_put.sql");
const RELEASE: &str = include_str!("../../sql/draft/held_release.sql");
const LIST: &str = include_str!("../../sql/draft/held_list.sql");
const GET: &str = include_str!("../../sql/draft/held_get.sql");

/// A reminder waiting for its message to leave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub draft: DraftId,
    pub account: AccountId,
    /// The `Message-ID` the message goes with.
    pub message_id: RfcMessageId,
    /// The conversation a reply answers.
    pub thread: Option<ThreadId>,
    /// When the reminder is due.
    pub at: Timestamp,
    /// When the message leaves.
    pub set: Timestamp,
}

/// Holds a reminder for a draft, replacing the one it had. [`StoreError::Conflict`] when its
/// account is not stored or its thread, if named, is not.
pub async fn hold(write: &mut Write, held: &Held) -> Result<(), StoreError> {
    sqlx::query(PUT)
        .bind(codec::id_blob(held.draft.as_uuid()))
        .bind(held.account.as_str())
        .bind(held.message_id.as_str())
        .bind(held.thread.map(|thread| codec::id_blob(thread.as_uuid())))
        .bind(codec::millis(held.at))
        .bind(codec::millis(held.set))
        .execute(write.connection())
        .await?;
    write.touch(Areas::DRAFTS);
    Ok(())
}

/// Lets a draft's reminder go. Whether it held one.
pub async fn release(write: &mut Write, draft: DraftId) -> Result<bool, StoreError> {
    let done = sqlx::query(RELEASE)
        .bind(codec::id_blob(draft.as_uuid()))
        .execute(write.connection())
        .await?;
    let released = done.rows_affected() > 0;
    if released {
        write.touch(Areas::DRAFTS);
    }
    Ok(released)
}

/// Every held reminder, the earliest set first.
pub async fn held(reads: &mut impl Reads) -> Result<Vec<Held>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    rows.iter().map(held_of).collect()
}

/// The reminder held for a draft, if there is one.
pub async fn held_for(reads: &mut impl Reads, draft: DraftId) -> Result<Option<Held>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::id_blob(draft.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(held_of).transpose()
}

fn held_of(row: &SqliteRow) -> Result<Held, StoreError> {
    let what = "held reminder";
    let text = row.try_get::<String, _>("message_id")?;
    Ok(Held {
        draft: DraftId::from_uuid(
            codec::id_from(&row.try_get::<Vec<u8>, _>("draft")?).map_err(unreadable(what))?,
        ),
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(what))?,
        message_id: codec::rfc_from(&text).map_err(unreadable(what))?,
        thread: row
            .try_get::<Option<Vec<u8>>, _>("thread")?
            .map(|bytes| codec::id_from(&bytes).map(ThreadId::from_uuid))
            .transpose()
            .map_err(unreadable(what))?,
        at: codec::instant_from(row.try_get("due_at")?).map_err(unreadable(what))?,
        set: codec::instant_from(row.try_get("set_at")?).map_err(unreadable(what))?,
    })
}
