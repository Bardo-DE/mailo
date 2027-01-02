//! History: the table `opened`, which conversations the person opened and when they last did.

use jiff::Timestamp;
use mail_domain::ThreadId;
use mail_logic::history::Opened;
use sqlx::Row;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

#[cfg(test)]
mod tests;

const RECORD: &str = include_str!("../sql/history/record.sql");
const FORGET_BEFORE: &str = include_str!("../sql/history/forget_before.sql");
const RECENT: &str = include_str!("../sql/history/recent.sql");
const FORGET: &str = include_str!("../sql/history/forget.sql");
const CLEAR: &str = include_str!("../sql/history/clear.sql");

/// Notes that `thread` was opened at `at`: it moves to the newest, unless it was opened later
/// already, and everything last opened before `mail_logic::history::cutoff(at)` is forgotten. A
/// conversation the store does not hold is not recorded. Whether `thread` was.
pub async fn record(
    write: &mut Write,
    thread: ThreadId,
    at: Timestamp,
) -> Result<bool, StoreError> {
    let done = sqlx::query(RECORD)
        .bind(codec::id_blob(thread.as_uuid()))
        .bind(codec::millis(at))
        .execute(write.connection())
        .await?;
    let recorded = done.rows_affected() > 0;
    if recorded {
        write.touch_thread(thread);
    }
    let forgotten = sqlx::query(FORGET_BEFORE)
        .bind(codec::millis(mail_logic::history::cutoff(at)))
        .fetch_all(write.connection())
        .await?;
    for row in &forgotten {
        let gone = codec::id_from(&row.try_get::<Vec<u8>, _>("thread")?)
            .map_err(unreadable("opened thread"))?;
        write.touch_thread(ThreadId::from_uuid(gone));
    }
    Ok(recorded)
}

/// Takes `thread` out of History. When it was in it, the open it was there for, which
/// [`record`] puts back.
pub async fn forget(write: &mut Write, thread: ThreadId) -> Result<Option<Opened>, StoreError> {
    let row = sqlx::query(FORGET)
        .bind(codec::id_blob(thread.as_uuid()))
        .fetch_optional(write.connection())
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let at = codec::instant_from(row.try_get("opened_at")?).map_err(unreadable("opened thread"))?;
    write.touch_thread(thread);
    Ok(Some(Opened { thread, at }))
}

/// Takes every conversation out of History. The conversations themselves are not touched.
pub async fn clear(write: &mut Write) -> Result<(), StoreError> {
    let forgotten = sqlx::query(CLEAR).fetch_all(write.connection()).await?;
    for row in &forgotten {
        let gone = codec::id_from(&row.try_get::<Vec<u8>, _>("thread")?)
            .map_err(unreadable("opened thread"))?;
        write.touch_thread(ThreadId::from_uuid(gone));
    }
    Ok(())
}

/// The conversations in History, newest open first, ties by thread id.
pub async fn recent(reads: &mut impl Reads) -> Result<Vec<Opened>, StoreError> {
    let rows = sqlx::query(RECENT).fetch_all(reads.connection()).await?;
    rows.iter()
        .map(|row| {
            let what = "opened thread";
            Ok(Opened {
                thread: ThreadId::from_uuid(
                    codec::id_from(&row.try_get::<Vec<u8>, _>("thread")?)
                        .map_err(unreadable(what))?,
                ),
                at: codec::instant_from(row.try_get("opened_at")?).map_err(unreadable(what))?,
            })
        })
        .collect()
}
