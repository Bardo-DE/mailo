//! History: the table `opened`, which conversations the person opened and when they last did.

use jiff::Timestamp;
use mail_domain::ThreadId;
use sqlx::Row;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

#[cfg(test)]
mod tests;

const RECORD: &str = include_str!("../sql/history/record.sql");
const FORGET_BEFORE: &str = include_str!("../sql/history/forget_before.sql");
const RECENT: &str = include_str!("../sql/history/recent.sql");

/// A conversation in History and when it was last opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opened {
    pub thread: ThreadId,
    pub at: Timestamp,
}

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
