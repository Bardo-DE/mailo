//! A Graph folder being listed again from the start, its delta link having expired: the table
//! `relisting` holds what it held before, so what the new listing does not name can be told from
//! what was never there.

use mail_domain::{MailboxRef, MessageId};
use sqlx::Row;

use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write, folder, message};

#[cfg(test)]
mod tests;

const BEGIN: &str = include_str!("../sql/relisting/begin.sql");
const ANY: &str = include_str!("../sql/relisting/any.sql");
const LEFT: &str = include_str!("../sql/relisting/left.sql");
const SETTLE: &str = include_str!("../sql/relisting/settle.sql");

/// Notes what `mailbox` holds, before its addresses are dropped.
pub async fn begin(write: &mut Write, mailbox: &MailboxRef) -> Result<(), StoreError> {
    let Some(folder) = folder::id_of(write, &mailbox.account, &mailbox.path).await? else {
        return Ok(());
    };
    sqlx::query(BEGIN)
        .bind(folder)
        .execute(write.connection())
        .await?;
    Ok(())
}

/// Whether `mailbox` has messages a listing from the start is still to account for.
pub async fn waits(reads: &mut impl Reads, mailbox: &MailboxRef) -> Result<bool, StoreError> {
    let Some(folder) = folder::id_of(reads, &mailbox.account, &mailbox.path).await? else {
        return Ok(false);
    };
    let row = sqlx::query(ANY)
        .bind(folder)
        .fetch_optional(reads.connection())
        .await?;
    Ok(row.is_some())
}

/// The messages `mailbox` held that have no address now that it has been listed whole, and that
/// no queued work and no lost move names: the server no longer has them there, and the caller
/// removes them. The rest of the note is done with.
pub async fn left(write: &mut Write, mailbox: &MailboxRef) -> Result<Vec<MessageId>, StoreError> {
    let Some(folder) = folder::id_of(write, &mailbox.account, &mailbox.path).await? else {
        return Ok(Vec::new());
    };
    let left = sqlx::query(LEFT)
        .bind(folder)
        .fetch_all(write.connection())
        .await?
        .iter()
        .map(|row| message::message_id(&row.try_get::<Vec<u8>, _>("message")?))
        .collect::<Result<Vec<_>, _>>()?;
    sqlx::query(SETTLE)
        .bind(folder)
        .execute(write.connection())
        .await?;
    Ok(left)
}
