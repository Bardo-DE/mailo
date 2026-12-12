//! Keeping a thread's row equal to what its messages say.

use std::collections::BTreeSet;

use mail_domain::ThreadId;
use sqlx::{QueryBuilder, Row, Sqlite};

use super::INSERT_ROWS;
use crate::codec::{self, unreadable};
use crate::message::Record;
use crate::transaction::sealed::Sealed;
use crate::{StoreError, Write};

const ENSURE: &str = include_str!("../../sql/thread/ensure.sql");
const NEWEST_FACTS: &str = include_str!("../../sql/thread/newest_facts.sql");
const REFRESH: &str = include_str!("../../sql/thread/refresh.sql");
const DELETE: &str = include_str!("../../sql/thread/delete.sql");
const ROLES_PRUNE: &str = include_str!("../../sql/thread/roles_prune.sql");
const ROLES_ADD: &str = include_str!("../../sql/thread/roles_add.sql");
const LABELS_PRUNE: &str = include_str!("../../sql/thread/labels_prune.sql");
const LABELS_ADD: &str = include_str!("../../sql/thread/labels_add.sql");

/// Makes the thread of each of `firsts`, messages about to be written, where there is none: a
/// row for each message to refer to, whose aggregates [`refresh`] then sets. Of several messages
/// naming one thread, the first of them makes it.
pub(crate) async fn ensure_all(write: &mut Write, firsts: &[&Record]) -> Result<(), StoreError> {
    for rows in firsts.chunks(INSERT_ROWS) {
        let mut query = QueryBuilder::<Sqlite>::new(ENSURE);
        query.push_values(rows, |mut row, first| {
            let (sort_subject, sort_sender) =
                mail_logic::sorting::sort_keys(&first.subject, first.from.as_ref());
            let message = codec::id_blob(first.id.as_uuid());
            row.push_bind(codec::id_blob(first.thread.as_uuid()))
                .push_bind(first.account.as_str().to_owned())
                .push("0")
                .push("0")
                .push("0")
                .push("0")
                .push_bind(codec::millis(first.date))
                .push_bind(message.clone())
                .push_bind(message)
                .push_bind(first.subject.clone())
                .push_bind(sort_subject)
                .push_bind(sort_sender)
                .push("0")
                .push("NULL");
        });
        query.build().execute(write.connection()).await?;
    }
    Ok(())
}

/// Recomputes the aggregates, roles and labels of each of `threads`, once each, from the
/// messages they hold now, and says each changed. A thread left with no message is deleted.
///
/// Every message write that can change a thread calls this for the threads it touched, in its
/// own transaction; a caller that changes message rows by other means calls it too.
pub async fn refresh(write: &mut Write, threads: &[ThreadId]) -> Result<(), StoreError> {
    let threads: BTreeSet<ThreadId> = threads.iter().copied().collect();
    for thread in threads {
        refresh_one(write, thread).await?;
    }
    Ok(())
}

async fn refresh_one(write: &mut Write, thread: ThreadId) -> Result<(), StoreError> {
    let id = codec::id_blob(thread.as_uuid());
    write.touch_thread(thread);
    let newest = sqlx::query(NEWEST_FACTS)
        .bind(&id)
        .fetch_optional(write.connection())
        .await?;
    let Some(newest) = newest else {
        sqlx::query(DELETE)
            .bind(&id)
            .execute(write.connection())
            .await?;
        return Ok(());
    };
    let from = codec::sender_from(newest.try_get("from_name")?, newest.try_get("from_email")?)
        .map_err(unreadable("message sender"))?;
    let (sort_subject, sort_sender) =
        mail_logic::sorting::sort_keys(&newest.try_get::<String, _>("subject")?, from.as_ref());
    sqlx::query(REFRESH)
        .bind(&id)
        .bind(sort_subject)
        .bind(sort_sender)
        .execute(write.connection())
        .await?;
    for statement in [ROLES_PRUNE, ROLES_ADD, LABELS_PRUNE, LABELS_ADD] {
        sqlx::query(statement)
            .bind(&id)
            .execute(write.connection())
            .await?;
    }
    Ok(())
}
