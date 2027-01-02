//! The blocked senders: the table `blocked_sender`, one list for every account. A change here owes
//! each account's server its rules ([`crate::owed`]), whose script carries the list.

use jiff::Timestamp;
use mail_domain::SenderPattern;
use mail_logic::rules::server::ServerCopy;
use sqlx::Row;

use crate::codec;
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

#[cfg(test)]
mod tests;

const LIST: &str = include_str!("../sql/blocked/list.sql");
const ADD: &str = include_str!("../sql/blocked/add.sql");
const REMOVE: &str = include_str!("../sql/blocked/remove.sql");

/// What [`add`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    New,
    /// It was on the list already; nothing was written.
    Already,
}

/// Every blocked sender, in order.
pub async fn list(reads: &mut impl Reads) -> Result<Vec<SenderPattern>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    let mut blocked = Vec::with_capacity(rows.len());
    for row in &rows {
        let pattern: String = row.try_get("pattern")?;
        match SenderPattern::parse(&pattern) {
            Ok(pattern) => blocked.push(pattern),
            // A domain since listed as anyone's no longer blocks it whole, and does not hide the
            // rest of the list.
            Err(why) => log::warn!("a blocked sender is left out: {why}"),
        }
    }
    Ok(blocked)
}

/// Puts `pattern` on the list.
pub async fn add(
    write: &mut Write,
    pattern: &SenderPattern,
    now: Timestamp,
) -> Result<Added, StoreError> {
    let done = sqlx::query(ADD)
        .bind(pattern.to_string())
        .bind(codec::millis(now))
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(Added::Already);
    }
    changed(write).await?;
    Ok(Added::New)
}

/// Takes `pattern` off the list; nothing where it is not on it.
pub async fn remove(write: &mut Write, pattern: &SenderPattern) -> Result<(), StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(pattern.to_string())
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        changed(write).await?;
    }
    Ok(())
}

async fn changed(write: &mut Write) -> Result<(), StoreError> {
    crate::owed::owe_all(write, ServerCopy::Rules).await?;
    write.touch(Areas::RULES);
    Ok(())
}
