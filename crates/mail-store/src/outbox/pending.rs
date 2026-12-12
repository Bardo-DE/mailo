//! What an unconfirmed entry has already changed locally, per message, which an ingest lays back
//! over what the server says so that a change not yet sent does not flip back.

use mail_domain::{Change, MessageId, OutboxId, ThreadId};
use sqlx::Row;

use crate::codec::{self, from_json};
use crate::{Reads, StoreError, message};

const PENDING_THREAD: &str = include_str!("../../sql/outbox/pending_thread.sql");

/// The changes one entry has made to one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub message: MessageId,
    pub outbox: OutboxId,
    pub changes: Vec<Change>,
}

/// The pending changes of the messages of a thread, the earliest entry first: laid over the
/// server's word in the order the person made them.
pub async fn pending_for_thread(
    reads: &mut impl Reads,
    thread: ThreadId,
) -> Result<Vec<Pending>, StoreError> {
    let rows = sqlx::query(PENDING_THREAD)
        .bind(codec::id_blob(thread.as_uuid()))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            Ok(Pending {
                message: message::message_id(&row.try_get::<Vec<u8>, _>("message")?)?,
                outbox: OutboxId::from_i64(row.try_get("outbox")?),
                changes: from_json("pending changes", &row.try_get::<String, _>("changes")?)?,
            })
        })
        .collect()
}
