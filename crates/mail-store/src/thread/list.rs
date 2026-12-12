//! The list: a page of threads in one of the orders a list offers, and the counts beside it.

use jiff::Timestamp;
use mail_domain::{AccountId, Cursor, LabelId, MailboxRole, Page, PageReq, Property, SortDir};
use sqlx::{QueryBuilder, Row, Sqlite};
use uuid::Uuid;

use super::{ROW_HEAD, ThreadRow, row_of};
use crate::codec::{self, DecodeError, Word, unreadable};
use crate::{Reads, StoreError};

const MEMBERS_FEW_ROLE: &str = include_str!("../../sql/thread/members_few_role.sql");
const MEMBERS_FEW_LABEL: &str = include_str!("../../sql/thread/members_few_label.sql");
const UNREAD_BY_ROLE: &str = include_str!("../../sql/thread/unread_by_role.sql");
const UNREAD_BY_LABEL: &str = include_str!("../../sql/thread/unread_by_label.sql");
const COUNT_ALL: &str = include_str!("../../sql/thread/count_all.sql");
const COUNT_ROLE: &str = include_str!("../../sql/thread/count_role.sql");
const COUNT_LABEL: &str = include_str!("../../sql/thread/count_label.sql");

/// The most threads a role or a label can be in and still be where a list starts from: the page
/// of a place that small is found by reading its members and sorting them, where the date order
/// would walk every thread there is to find them. Past it the order of the list is the start,
/// and a page of a place that big is found in the first rows of it.
const FEW_TO_LIST: i64 = 500;

/// Where a list looks: everywhere, one role, or one label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Everywhere,
    Role(MailboxRole),
    Label(LabelId),
}

/// What a list or a count is over: one account's threads or every account's, in a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub account: Option<AccountId>,
    pub place: Place,
}

impl Scope {
    /// Every thread of `account`.
    pub fn account(account: &AccountId) -> Scope {
        Scope {
            account: Some(account.clone()),
            place: Place::Everywhere,
        }
    }

    /// The threads of `account` with a message in `role`.
    pub fn role(account: &AccountId, role: MailboxRole) -> Scope {
        Scope {
            account: Some(account.clone()),
            place: Place::Role(role),
        }
    }

    /// The threads of `account` with a message labelled `label`.
    pub fn label(account: &AccountId, label: LabelId) -> Scope {
        Scope {
            account: Some(account.clone()),
            place: Place::Label(label),
        }
    }
}

/// What a list is sorted by. Each has an index that matches its order, so a page is read from
/// the index and a long list costs the page and not the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadOrder {
    Date,
    Subject,
    Sender,
    Size,
    Unread,
    Starred,
}

impl ThreadOrder {
    /// The order that sorts by `property`, for those a list offers: not the pin, which
    /// [`super::pinned`] lists, and not the paperclip, which no menu offers.
    pub fn of(property: Property) -> Option<ThreadOrder> {
        match property {
            Property::Date => Some(ThreadOrder::Date),
            Property::Subject => Some(ThreadOrder::Subject),
            Property::From | Property::Sender => Some(ThreadOrder::Sender),
            Property::Size => Some(ThreadOrder::Size),
            Property::Unread => Some(ThreadOrder::Unread),
            Property::Starred => Some(ThreadOrder::Starred),
            Property::Attachments | Property::Pin => None,
        }
    }

    /// The column the order sorts by before the date and the id, and what it holds.
    fn leading(self) -> Option<(&'static str, Kind)> {
        match self {
            ThreadOrder::Date => None,
            ThreadOrder::Subject => Some(("t.sort_subject", Kind::Text)),
            ThreadOrder::Sender => Some(("t.sort_sender", Kind::Text)),
            ThreadOrder::Size => Some(("t.size", Kind::Int)),
            ThreadOrder::Unread => Some(("t.unread_count", Kind::Int)),
            ThreadOrder::Starred => Some(("t.starred_count", Kind::Int)),
        }
    }
}

/// A page of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListQuery {
    pub scope: Scope,
    pub order: ThreadOrder,
    pub dir: SortDir,
    /// Only threads with an unread message.
    pub unread_only: bool,
    /// Leave out the threads snoozed past this time.
    pub snoozed_past: Option<Timestamp>,
    pub page: PageReq,
}

/// What a column of the keyset holds, so a cursor's text is bound back as the type the column
/// compares as: SQLite orders every number before every text.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Text,
    Int,
    Id,
}

enum Bound {
    Text(String),
    Int(i64),
    Id(Vec<u8>),
}

/// One page of threads, in the order asked, resuming after the cursor of the page before.
///
/// Keyset, not offset: the position is the last row's values for the order's columns, then the
/// date and the id, which make the order total, so mail arriving mid-scroll skips and repeats
/// nothing.
pub async fn page(
    reads: &mut impl Reads,
    query: &ListQuery,
) -> Result<Page<ThreadRow>, StoreError> {
    let few = match query.scope.place {
        Place::Everywhere => false,
        Place::Role(role) => {
            let members: i64 = sqlx::query_scalar(MEMBERS_FEW_ROLE)
                .bind(role.word())
                .bind(FEW_TO_LIST + 1)
                .fetch_one(reads.connection())
                .await?;
            members <= FEW_TO_LIST
        }
        Place::Label(label) => {
            let members: i64 = sqlx::query_scalar(MEMBERS_FEW_LABEL)
                .bind(codec::id_blob(label.as_uuid()))
                .bind(FEW_TO_LIST + 1)
                .fetch_one(reads.connection())
                .await?;
            members <= FEW_TO_LIST
        }
    };
    let mut builder = page_builder(query, few, "")?;
    let rows: Vec<sqlx::sqlite::SqliteRow> = builder.build().fetch_all(reads.connection()).await?;
    let mut items = rows.iter().map(row_of).collect::<Result<Vec<_>, _>>()?;
    let limit = usize::try_from(query.page.limit).unwrap_or(usize::MAX);
    let next = if items.len() > limit {
        items.truncate(limit);
        items.last().map(|last| encode_cursor(query.order, last))
    } else {
        None
    };
    Ok(Page { items, next })
}

/// The statement of a page, behind `prefix` (empty, or `EXPLAIN QUERY PLAN ` for a test that
/// asks how it runs).
pub(super) fn page_builder(
    query: &ListQuery,
    few: bool,
    prefix: &'static str,
) -> Result<QueryBuilder<Sqlite>, StoreError> {
    let mut columns: Vec<(&'static str, Kind)> = query.order.leading().into_iter().collect();
    columns.push(("t.last_date", Kind::Int));
    columns.push(("t.id", Kind::Id));
    let (dir, past) = match query.dir {
        SortDir::Asc => (" ASC", ">"),
        SortDir::Desc => (" DESC", "<"),
    };

    let mut builder = QueryBuilder::<Sqlite>::new(prefix);
    builder.push(ROW_HEAD);
    builder.push(" WHERE 1 = 1");
    push_scope(&mut builder, &query.scope, few);
    if query.unread_only {
        builder.push(" AND t.unread_count > 0");
    }
    if let Some(now) = query.snoozed_past {
        builder
            .push(" AND (t.snoozed_until IS NULL OR t.snoozed_until <= ")
            .push_bind(codec::millis(now))
            .push(")");
    }
    if let Some(after) = &query.page.after {
        let values = decode_cursor(after, &columns)?;
        builder.push(" AND (");
        builder.push(
            columns
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>()
                .join(", "),
        );
        builder.push(") ").push(past).push(" (");
        for (at, value) in values.into_iter().enumerate() {
            if at > 0 {
                builder.push(", ");
            }
            match value {
                Bound::Text(text) => builder.push_bind(text),
                Bound::Int(number) => builder.push_bind(number),
                Bound::Id(bytes) => builder.push_bind(bytes),
            };
        }
        builder.push(")");
    }
    builder.push(" ORDER BY ");
    builder.push(
        columns
            .iter()
            .map(|(name, _)| format!("{name}{dir}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    // One more than the page, which says whether another page follows without a second query.
    builder
        .push(" LIMIT ")
        .push_bind(i64::from(query.page.limit) + 1);

    Ok(builder)
}

/// How many threads are in the scope, and with an unread message when `unread_only`.
pub async fn count(
    reads: &mut impl Reads,
    scope: &Scope,
    unread_only: bool,
) -> Result<u64, StoreError> {
    let counted: i64 = count_builder(scope, unread_only, "")
        .build_query_scalar()
        .fetch_one(reads.connection())
        .await?;
    codec::count_of(counted).map_err(unreadable("thread count"))
}

/// The statement of a count, behind `prefix` as [`page_builder`]'s is.
pub(super) fn count_builder(
    scope: &Scope,
    unread_only: bool,
    prefix: &'static str,
) -> QueryBuilder<Sqlite> {
    let mut builder = QueryBuilder::<Sqlite>::new(prefix);
    match scope.place {
        Place::Everywhere => {
            builder.push(COUNT_ALL);
        }
        Place::Role(role) => {
            builder.push(COUNT_ROLE).push_bind(role.word());
        }
        Place::Label(label) => {
            builder
                .push(COUNT_LABEL)
                .push_bind(codec::id_blob(label.as_uuid()));
        }
    }
    if let Some(account) = &scope.account {
        builder
            .push(" AND t.account = ")
            .push_bind(account.as_str().to_owned());
    }
    if unread_only {
        builder.push(" AND t.unread_count > 0");
    }
    builder
}

/// How many threads with an unread message each role has, for one account or all of them. A role
/// with none is not listed.
pub async fn unread_by_role(
    reads: &mut impl Reads,
    account: Option<&AccountId>,
) -> Result<Vec<(MailboxRole, u64)>, StoreError> {
    let rows: Vec<sqlx::sqlite::SqliteRow> = unread_builder(
        UNREAD_BY_ROLE,
        account,
        " GROUP BY r.role ORDER BY r.role",
        "",
    )
    .build()
    .fetch_all(reads.connection())
    .await?;
    rows.iter()
        .map(|row| {
            let role = MailboxRole::from_word(&row.try_get::<String, _>("member")?)
                .map_err(unreadable("thread role"))?;
            let unread = codec::count_of(row.try_get("unread")?).map_err(unreadable("count"))?;
            Ok((role, unread))
        })
        .collect()
}

/// An unread-by-member statement: `head`, the account's clause, `tail`, behind `prefix`.
pub(super) fn unread_builder(
    head: &'static str,
    account: Option<&AccountId>,
    tail: &'static str,
    prefix: &'static str,
) -> QueryBuilder<Sqlite> {
    let mut builder = QueryBuilder::<Sqlite>::new(prefix);
    builder.push(head);
    if let Some(account) = account {
        builder
            .push(" AND t.account = ")
            .push_bind(account.as_str().to_owned());
    }
    builder.push(tail);
    builder
}

/// How many threads with an unread message each label has, for one account or all of them. A
/// label with none is not listed.
pub async fn unread_by_label(
    reads: &mut impl Reads,
    account: Option<&AccountId>,
) -> Result<Vec<(LabelId, u64)>, StoreError> {
    let rows: Vec<sqlx::sqlite::SqliteRow> = unread_builder(
        UNREAD_BY_LABEL,
        account,
        " GROUP BY l.label ORDER BY l.label",
        "",
    )
    .build()
    .fetch_all(reads.connection())
    .await?;
    rows.iter()
        .map(|row| {
            let hex = row.try_get::<String, _>("member")?;
            let label = Uuid::parse_str(&hex).map(LabelId::from_uuid).map_err(|_| {
                unreadable("thread label")(DecodeError::Word {
                    kind: "label id",
                    word: hex.clone(),
                })
            })?;
            let unread = codec::count_of(row.try_get("unread")?).map_err(unreadable("count"))?;
            Ok((label, unread))
        })
        .collect()
}

/// The `WHERE` of the account and the place.
///
/// With `from_members`, the place's member threads drive the query: SQLite reads them from
/// `thread_role` or `thread_label` and looks each thread up. The account test is written `+t.account`
/// so it is checked on those rows rather than used to walk the account's every thread, which
/// SQLite, without statistics, would otherwise prefer. This suits a place of few threads and any
/// count. Without it, each thread of the list's own order is probed for the place, which suits a
/// page of a place of many threads.
pub(crate) fn push_scope(builder: &mut QueryBuilder<Sqlite>, scope: &Scope, from_members: bool) {
    if let Some(account) = &scope.account {
        builder
            .push(if from_members {
                " AND +t.account = "
            } else {
                " AND t.account = "
            })
            .push_bind(account.as_str().to_owned());
    }
    match scope.place {
        Place::Everywhere => {}
        Place::Role(role) => {
            builder.push(if from_members {
                " AND t.id IN (SELECT thread FROM thread_role WHERE role = "
            } else {
                " AND EXISTS (SELECT 1 FROM thread_role m WHERE m.thread = t.id AND m.role = "
            });
            builder.push_bind(role.word()).push(")");
        }
        Place::Label(label) => {
            builder.push(if from_members {
                " AND t.id IN (SELECT thread FROM thread_label WHERE label = "
            } else {
                " AND EXISTS (SELECT 1 FROM thread_label m WHERE m.thread = t.id AND m.label = "
            });
            builder.push_bind(codec::id_blob(label.as_uuid())).push(")");
        }
    }
}

/// Between the values of a cursor.
const SEPARATOR: char = '\u{1f}';

/// The position after `last` in `order`: its values for the order's columns.
fn encode_cursor(order: ThreadOrder, last: &ThreadRow) -> Cursor {
    let mut values = Vec::new();
    match order {
        ThreadOrder::Date => {}
        ThreadOrder::Subject => values.push(last.sort_subject.clone()),
        ThreadOrder::Sender => values.push(last.sort_sender.clone()),
        ThreadOrder::Size => values.push(codec::int_of(last.size).to_string()),
        ThreadOrder::Unread => values.push(last.unread_count.to_string()),
        ThreadOrder::Starred => values.push(last.starred_count.to_string()),
    }
    values.push(codec::millis(last.last_date).to_string());
    values.push(last.id.as_uuid().simple().to_string());
    Cursor(values.join(&SEPARATOR.to_string()))
}

/// The values of a cursor for `columns`, split from the right so that a subject which holds the
/// separator is still one value: only the first column is free text.
fn decode_cursor(
    cursor: &Cursor,
    columns: &[(&'static str, Kind)],
) -> Result<Vec<Bound>, StoreError> {
    let bad = || {
        unreadable("cursor")(DecodeError::Word {
            kind: "cursor",
            word: cursor.0.clone(),
        })
    };
    let mut parts: Vec<&str> = cursor.0.rsplitn(columns.len(), SEPARATOR).collect();
    if parts.len() != columns.len() {
        return Err(bad());
    }
    parts.reverse();
    parts
        .into_iter()
        .zip(columns)
        .map(|(part, (_, kind))| match kind {
            Kind::Text => Ok(Bound::Text(part.to_owned())),
            Kind::Int => part.parse().map(Bound::Int).map_err(|_| bad()),
            Kind::Id => Uuid::parse_str(part)
                .map(|id| Bound::Id(codec::id_blob(&id)))
                .map_err(|_| bad()),
        })
        .collect()
}
