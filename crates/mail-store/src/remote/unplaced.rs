//! Messages the server moved to no address it said: kept here, waiting for a sync to find them.
//!
//! Each row counts the syncs that should have found the message and the passes that did not look
//! (`mail_logic::dispatch::Unplaced::after_pass`), and `given_up` says when a queued operation on
//! it stops waiting. A message found, or addressed again, stops being unplaced.

use mail_domain::{AccountId, MessageId};
use mail_logic::dispatch::Unplaced;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, unreadable};
use crate::in_list;
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write, message};

const PUT: &str = include_str!("../../sql/remote/unplaced_put.sql");
const GET: &str = include_str!("../../sql/remote/unplaced_get.sql");
const OF_ACCOUNT: &str = include_str!("../../sql/remote/unplaced_of_account.sql");
const COUNTS: &str = include_str!("../../sql/remote/unplaced_counts.sql");
const AMONG: &str = include_str!("../../sql/remote/unplaced_among.sql");
const CLEAR: &str = include_str!("../../sql/remote/unplaced_clear.sql");

/// Starts the wait for `message`, afresh, in `folder` (the row id of the folder the move filed
/// it into) where that is known.
pub(super) async fn put(
    write: &mut Write,
    message: MessageId,
    folder: Option<i64>,
) -> Result<(), StoreError> {
    sqlx::query(PUT)
        .bind(codec::id_blob(message.as_uuid()))
        .bind(folder)
        .execute(write.connection())
        .await?;
    Ok(())
}

/// Ends the wait for `message`, if it had one.
pub(super) async fn clear(write: &mut Write, message: MessageId) -> Result<(), StoreError> {
    sqlx::query(CLEAR)
        .bind(codec::id_blob(message.as_uuid()))
        .execute(write.connection())
        .await?;
    Ok(())
}

/// How long `message` has been looked for, if it is waiting for a sync to find it.
pub async fn of(
    reads: &mut impl Reads,
    message: MessageId,
) -> Result<Option<Unplaced>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::id_blob(message.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(waiting).transpose()
}

/// Whether `message` is waiting for a sync to find it.
pub async fn is(reads: &mut impl Reads, message: MessageId) -> Result<bool, StoreError> {
    Ok(of(reads, message).await?.is_some())
}

/// Which of `messages` are waiting for a sync to find them.
pub async fn among(
    reads: &mut impl Reads,
    messages: &[MessageId],
) -> Result<Vec<MessageId>, StoreError> {
    in_list::rows(reads, AMONG, messages, ")")
        .await?
        .iter()
        .map(|row| message::message_id(&row.try_get::<Vec<u8>, _>("message")?))
        .collect()
}

/// The folder `message` was moved into, while it waits and where that is known.
pub async fn into(
    reads: &mut impl Reads,
    message: MessageId,
) -> Result<Option<String>, StoreError> {
    Ok(of(reads, message)
        .await?
        .and_then(|waiting| waiting.mailbox))
}

/// One pass of `account` has synced the folders `synced` in full. Every message of the account
/// still waiting was not found by it, and that counts against its wait: as a sync that missed it
/// where its folder is among `synced`, otherwise as a pass that did not look.
pub async fn pass(
    write: &mut Write,
    account: &AccountId,
    synced: &[String],
) -> Result<(), StoreError> {
    let rows = sqlx::query(OF_ACCOUNT)
        .bind(account.as_str())
        .fetch_all(write.connection())
        .await?;
    for row in &rows {
        let id = message::message_id(&row.try_get::<Vec<u8>, _>("message")?)?;
        let mut waiting = waiting(row)?;
        waiting.after_pass(synced);
        sqlx::query(COUNTS)
            .bind(codec::id_blob(id.as_uuid()))
            .bind(codec::uint_of(waiting.syncs))
            .bind(codec::uint_of(waiting.passes))
            .execute(write.connection())
            .await?;
    }
    if !rows.is_empty() {
        write.touch_account(account.clone());
    }
    Ok(())
}

fn waiting(row: &SqliteRow) -> Result<Unplaced, StoreError> {
    Ok(Unplaced {
        mailbox: row.try_get("folder")?,
        syncs: codec::uint_from(row.try_get("syncs")?).map_err(unreadable("unplaced syncs"))?,
        passes: codec::uint_from(row.try_get("passes")?).map_err(unreadable("unplaced passes"))?,
    })
}
