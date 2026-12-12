//! The list of messages: a page of them in one of the orders a list offers, each with the thread
//! it is in, as a list that shows one row for each message is laid out.

use std::collections::HashMap;

use jiff::Timestamp;
use mail_domain::{Cursor, Filter, MessageId, Page, PageReq, SortDir, ThreadId};
use sqlx::{QueryBuilder, Row, Sqlite};

use super::{Stored, get_many, message_id};
use crate::keyset::{self, Column, Kind};
use crate::thread::{Scope, ThreadRow, few_members, push_scope};
use crate::{Reads, StoreError, thread};

const HEAD: &str = include_str!("../../sql/message/page_head.sql");

/// What a list of messages is sorted by. Each has an index that matches its order, so a page is
/// read from the index and a long list costs the page and not the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageOrder {
    Date,
    Subject,
    Sender,
    Size,
}

impl MessageOrder {
    /// The column the order sorts by before the date and the id, and what it holds. A message
    /// with no sender sorts as one whose sender is empty.
    fn leading(self) -> Option<Column> {
        match self {
            MessageOrder::Date => None,
            MessageOrder::Subject => Some(("x.subject", Kind::Text)),
            MessageOrder::Sender => Some(("coalesce(x.from_email, '')", Kind::Text)),
            MessageOrder::Size => Some(("x.size", Kind::Int)),
        }
    }

    /// The columns of the keyset: the order's own, then the date and the id, which make it total.
    fn columns(self) -> Vec<Column> {
        self.leading()
            .into_iter()
            .chain([("x.date", Kind::Int), ("x.id", Kind::Id)])
            .collect()
    }

    /// The position of `message` in this order: its values for the columns of the keyset.
    fn cursor(self, message: &Stored) -> Cursor {
        let record = &message.record;
        let leading = match self {
            MessageOrder::Date => None,
            MessageOrder::Subject => Some(record.subject.clone()),
            MessageOrder::Sender => Some(
                record
                    .from
                    .as_ref()
                    .map_or_else(String::new, |from| from.email.as_str().to_owned()),
            ),
            MessageOrder::Size => Some(crate::codec::int_of(message.size).to_string()),
        };
        keyset::cursor(leading.into_iter().chain([
            crate::codec::millis(record.date).to_string(),
            record.id.as_uuid().simple().to_string(),
        ]))
    }
}

/// A message in a list, with the thread it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRow {
    pub message: Stored,
    pub thread: ThreadRow,
    /// The position of this row: the cursor of a page that resumes after it.
    pub at: Cursor,
}

/// One page of messages, in the order asked, resuming after the cursor of the page before.
///
/// A message is listed when its thread is in `scope` and satisfies `filter`: a thread with
/// several such messages is listed once for each, and a message is listed whatever the filter
/// says of the message itself. `now` resolves the filter's relative dates and its snooze.
///
/// Keyset, as [`crate::thread::page`] is: the position is the last row's values for the order's
/// columns, then the date and the id.
pub async fn page(
    reads: &mut impl Reads,
    filter: &Filter,
    scope: &Scope,
    now: Timestamp,
    order: MessageOrder,
    dir: SortDir,
    page: &PageReq,
) -> Result<Page<MessageRow>, StoreError> {
    let few = few_members(reads, scope).await?;
    let mut builder = page_builder(filter, scope, now, order, dir, page, few, "")?;
    let ids = builder
        .build()
        .fetch_all(reads.connection())
        .await?
        .iter()
        .map(|row| message_id(&row.try_get::<Vec<u8>, _>("id")?))
        .collect::<Result<Vec<MessageId>, _>>()?;
    let messages = get_many(reads, &ids).await?;
    let threads = threads_of(reads, &messages).await?;
    let rows = messages
        .into_iter()
        .map(|message| {
            let thread = threads
                .get(&message.record.thread)
                .cloned()
                .ok_or(StoreError::NotFound { what: "thread" })?;
            Ok(MessageRow {
                at: order.cursor(&message),
                message,
                thread,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok(keyset::page_of(rows, page, |last| last.at.clone()))
}

/// The thread of each of `messages`, by id.
async fn threads_of(
    reads: &mut impl Reads,
    messages: &[Stored],
) -> Result<HashMap<ThreadId, ThreadRow>, StoreError> {
    let mut ids: Vec<ThreadId> = messages
        .iter()
        .map(|message| message.record.thread)
        .collect();
    ids.sort();
    ids.dedup();
    Ok(thread::get_many(reads, &ids)
        .await?
        .into_iter()
        .map(|row| (row.id, row))
        .collect())
}

/// The statement of a page of ids, behind `prefix` (empty, or `EXPLAIN QUERY PLAN ` for a test
/// that asks how it runs).
#[expect(
    clippy::too_many_arguments,
    reason = "the statement is made of exactly what a page asks, and `few` is what reading the place decided"
)]
pub(super) fn page_builder(
    filter: &Filter,
    scope: &Scope,
    now: Timestamp,
    order: MessageOrder,
    dir: SortDir,
    page: &PageReq,
    few: bool,
    prefix: &'static str,
) -> Result<QueryBuilder<Sqlite>, StoreError> {
    let columns = order.columns();
    let mut builder = QueryBuilder::<Sqlite>::new(prefix);
    builder.push(HEAD);
    builder.push(" WHERE 1 = 1");
    push_scope(&mut builder, scope, few);
    // The same account, said of the message too: its index is the one a list in date order reads.
    if let Some(account) = &scope.account {
        builder
            .push(" AND x.account = ")
            .push_bind(account.as_str().to_owned());
    }
    builder.push(" AND ");
    crate::filter::push(&mut builder, filter, now);
    keyset::push_after(&mut builder, page.after.as_ref(), &columns, dir)?;
    keyset::push_order(&mut builder, &columns, dir, page);
    Ok(builder)
}
