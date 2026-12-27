//! Whether each message came through a mailing list: the `message.via_list` column. The store
//! reads no headers; whoever has a message's bytes says what they say.

use mail_domain::{BlobHash, MessageId, Via};
use sqlx::Row;

use super::message_id;
use crate::codec::{self, unreadable};
use crate::thread::thread_id;
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

const SET: &str = include_str!("../../sql/message/via_set.sql");
const OF: &str = include_str!("../../sql/message/via_of.sql");
const UNREAD: &str = include_str!("../../sql/message/via_unread.sql");

/// Keeps what is known of how the message `id` arrived. [`Via::Unknown`] writes nothing, and a
/// message once known to be a list's stays so. Nothing for a message that is not held.
pub async fn set_via(write: &mut Write, id: MessageId, via: Via) -> Result<(), StoreError> {
    let listed = match via {
        Via::List => true,
        Via::Direct => false,
        Via::Unknown => return Ok(()),
    };
    let row = sqlx::query(SET)
        .bind(codec::id_blob(id.as_uuid()))
        .bind(listed)
        .fetch_optional(write.connection())
        .await?;
    if let Some(row) = row {
        // A conversation's row says nothing of it, but a list filtered by it changes.
        let thread = thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?;
        write.touch_thread(thread);
    }
    Ok(())
}

/// What is known of how the message `id` arrived: [`Via::Unknown`] for one not held, too.
pub async fn via_of(reads: &mut impl Reads, id: MessageId) -> Result<Via, StoreError> {
    let row = sqlx::query(OF)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    let Some(row) = row else {
        return Ok(Via::Unknown);
    };
    Ok(match row.try_get::<Option<bool>, _>("via_list")? {
        Some(true) => Via::List,
        Some(false) => Via::Direct,
        None => Via::Unknown,
    })
}

/// At most `limit` messages held whole of which nothing is known yet, each with its raw blob, in
/// id order after `after`.
pub async fn via_unread(
    reads: &mut impl Reads,
    after: Option<MessageId>,
    limit: u32,
) -> Result<Vec<(MessageId, BlobHash)>, StoreError> {
    // The empty blob sorts before every id.
    let after = after.map_or_else(Vec::new, |id| codec::id_blob(id.as_uuid()));
    let rows = sqlx::query(UNREAD)
        .bind(after)
        .bind(i64::from(limit))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            let raw = codec::hash_from(&row.try_get::<Vec<u8>, _>("raw")?)
                .map_err(unreadable("raw blob"))?;
            Ok((message_id(&row.try_get::<Vec<u8>, _>("id")?)?, raw))
        })
        .collect()
}
