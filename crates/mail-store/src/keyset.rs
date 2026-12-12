//! The keyset of a page: the position a list resumes from, as the values of the columns it is
//! ordered by, and the clauses that make a statement start after it.
//!
//! The columns end in a key that is unique, so the order is total and a row that arrives while
//! a list is scrolled skips and repeats nothing.

use mail_domain::{Cursor, Page, PageReq, SortDir};
use sqlx::{QueryBuilder, Sqlite};
use uuid::Uuid;

use crate::StoreError;
use crate::codec::{self, DecodeError, unreadable};

/// What a column of the keyset holds, so a cursor's text is bound back as the type the column
/// compares as: SQLite orders every number before every text.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Kind {
    Text,
    Int,
    Id,
}

/// A column of the keyset, as the statement names it, and what it holds.
pub(crate) type Column = (&'static str, Kind);

enum Bound {
    Text(String),
    Int(i64),
    Id(Vec<u8>),
}

/// Between the values of a cursor.
const SEPARATOR: char = '\u{1f}';

/// Pushes `AND (columns) > (values)` (`<` for a descending list) for the position `after`, if
/// there is one. [`StoreError::Unreadable`] for a cursor that is not one of these columns'.
pub(crate) fn push_after(
    builder: &mut QueryBuilder<Sqlite>,
    after: Option<&Cursor>,
    columns: &[Column],
    dir: SortDir,
) -> Result<(), StoreError> {
    let Some(after) = after else {
        return Ok(());
    };
    let past = match dir {
        SortDir::Asc => ">",
        SortDir::Desc => "<",
    };
    let values = decode(after, columns)?;
    builder
        .push(" AND (")
        .push(names(columns, ", "))
        .push(") ")
        .push(past)
        .push(" (");
    let mut list = builder.separated(", ");
    for value in values {
        match value {
            Bound::Text(text) => list.push_bind(text),
            Bound::Int(number) => list.push_bind(number),
            Bound::Id(bytes) => list.push_bind(bytes),
        };
    }
    list.push_unseparated(")");
    Ok(())
}

/// Pushes the order of `columns` in `dir`, and a limit of one more than the page: which says
/// whether another page follows without a second query.
pub(crate) fn push_order(
    builder: &mut QueryBuilder<Sqlite>,
    columns: &[Column],
    dir: SortDir,
    page: &PageReq,
) {
    let direction = match dir {
        SortDir::Asc => " ASC",
        SortDir::Desc => " DESC",
    };
    builder
        .push(" ORDER BY ")
        .push(
            columns
                .iter()
                .map(|(name, _)| format!("{name}{direction}"))
                .collect::<Vec<_>>()
                .join(", "),
        )
        .push(" LIMIT ")
        .push_bind(i64::from(page.limit) + 1);
}

/// A cursor holding `values`, in the order of the columns.
pub(crate) fn cursor(values: impl IntoIterator<Item = String>) -> Cursor {
    Cursor(
        values
            .into_iter()
            .collect::<Vec<_>>()
            .join(&SEPARATOR.to_string()),
    )
}

/// `rows` as the page `page` asked for: the rows past the limit say another page follows, and
/// `cursor_of` makes its cursor from the last row kept.
pub(crate) fn page_of<T>(
    mut rows: Vec<T>,
    page: &PageReq,
    cursor_of: impl Fn(&T) -> Cursor,
) -> Page<T> {
    let limit = usize::try_from(page.limit).unwrap_or(usize::MAX);
    let next = (rows.len() > limit)
        .then(|| {
            rows.truncate(limit);
            rows.last().map(cursor_of)
        })
        .flatten();
    Page { items: rows, next }
}

fn names(columns: &[Column], separator: &str) -> String {
    columns
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(separator)
}

/// The values of a cursor for `columns`, split from the right so that a text which holds the
/// separator is still one value: only the first column is free text.
fn decode(cursor: &Cursor, columns: &[Column]) -> Result<Vec<Bound>, StoreError> {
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
