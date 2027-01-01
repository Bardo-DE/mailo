//! Messages whose bytes are to be read again: the `message.reread` column, which a migration sets
//! on what an older reading got wrong. The store reads no mail; whoever does says what it found.

use mail_domain::MessageId;
use sqlx::Row;

use super::write::address_rows;
use super::{Record, message_id};
use crate::codec;
use crate::search;
use crate::thread::{self, thread_id};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

const LIST: &str = include_str!("../../sql/message/reread_list.sql");
const DONE: &str = include_str!("../../sql/message/reread_done.sql");
const SET: &str = include_str!("../../sql/message/reread_set.sql");
const ADDRESS_NAME: &str = include_str!("../../sql/message/address_name.sql");
const RECOMPUTE_SIZE: &str = include_str!("../../sql/message/recompute_size.sql");

/// At most `limit` messages to read again, past `after`, in the order of their ids.
pub async fn to_reread(
    reads: &mut impl Reads,
    after: Option<MessageId>,
    limit: u32,
) -> Result<Vec<MessageId>, StoreError> {
    // The empty blob sorts before every id.
    let after = after.map_or_else(Vec::new, |id| codec::id_blob(id.as_uuid()));
    sqlx::query(LIST)
        .bind(after)
        .bind(i64::from(limit))
        .fetch_all(reads.connection())
        .await?
        .iter()
        .map(|row| message_id(&row.try_get::<Vec<u8>, _>("id")?))
        .collect()
}

/// `read` have been read again, whatever was found: they are not listed again.
pub async fn reread_done(write: &mut Write, read: &[MessageId]) -> Result<(), StoreError> {
    for id in read {
        sqlx::query(DONE)
            .bind(codec::id_blob(id.as_uuid()))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// Keeps the words of `records` as they have been read again: the subject, the text, and the
/// names of the sender and of everyone written to. Nothing else of a record is written. Each is
/// sized and indexed again and its thread refreshed; one no longer held is passed over.
pub async fn reread(write: &mut Write, records: &[Record]) -> Result<(), StoreError> {
    let mut threads = Vec::new();
    let mut held = Vec::new();
    for record in records {
        let key = codec::id_blob(record.id.as_uuid());
        let (from_name, _) = codec::sender_columns(record.from.as_ref());
        let row = sqlx::query(SET)
            .bind(&key)
            .bind(&record.subject)
            .bind(from_name)
            .bind(record.body.text())
            .fetch_optional(write.connection())
            .await?;
        let Some(row) = row else { continue };
        for (message, kind, position, name, _) in address_rows(&(key.clone(), record)) {
            sqlx::query(ADDRESS_NAME)
                .bind(message)
                .bind(kind)
                .bind(position)
                .bind(name)
                .execute(write.connection())
                .await?;
        }
        sqlx::query(RECOMPUTE_SIZE)
            .bind(&key)
            .execute(write.connection())
            .await?;
        threads.push(thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?);
        held.push(record.id);
    }
    thread::refresh(write, &threads).await?;
    search::index(write, &held).await
}
