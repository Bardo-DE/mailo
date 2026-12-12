//! Statements over a list of keys, run a chunk of the list at a time.
//!
//! SQLite bounds the parameters of a statement, so a long list of keys is read or written
//! [`IN_LIST`] at a time. The helpers here build the `IN (...)` list of a chunk, run the
//! statement for each chunk and gather what came back.

use mail_domain::{MessageId, RfcMessageId, ThreadId};
use sqlx::query_builder::Separated;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Sqlite};

use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write, codec};

/// How many keys one `IN (...)` list holds.
pub(crate) const IN_LIST: usize = 500;

/// A key that binds as one item of an `IN (...)` list.
pub(crate) trait Key {
    fn bind(&self, list: &mut Separated<'_, Sqlite, &'static str>);
}

impl Key for ThreadId {
    fn bind(&self, list: &mut Separated<'_, Sqlite, &'static str>) {
        list.push_bind(codec::id_blob(self.as_uuid()));
    }
}

impl Key for MessageId {
    fn bind(&self, list: &mut Separated<'_, Sqlite, &'static str>) {
        list.push_bind(codec::id_blob(self.as_uuid()));
    }
}

impl Key for RfcMessageId {
    fn bind(&self, list: &mut Separated<'_, Sqlite, &'static str>) {
        list.push_bind(self.as_str().to_owned());
    }
}

impl Key for Vec<u8> {
    fn bind(&self, list: &mut Separated<'_, Sqlite, &'static str>) {
        list.push_bind(self.clone());
    }
}

impl Key for i64 {
    fn bind(&self, list: &mut Separated<'_, Sqlite, &'static str>) {
        list.push_bind(*self);
    }
}

/// `query` with `keys` appended as the bound items of an open `IN (` list, then `tail`.
pub(crate) fn push_keys<K: Key>(query: &mut QueryBuilder<Sqlite>, keys: &[K], tail: &str) {
    let mut list = query.separated(", ");
    keys.iter().for_each(|key| key.bind(&mut list));
    list.push_unseparated(tail);
}

/// `head`, the `keys` as the bound items of an open `IN (` list, and `tail`.
pub(crate) fn in_list<K: Key>(head: &str, keys: &[K], tail: &str) -> QueryBuilder<Sqlite> {
    let mut query = QueryBuilder::<Sqlite>::new(head);
    push_keys(&mut query, keys, tail);
    query
}

/// The rows of the statement `build` makes for each chunk of `keys`, one chunk after another.
/// For a statement that binds more than the list.
pub(crate) async fn rows_by<K>(
    reads: &mut impl Reads,
    keys: &[K],
    build: impl Fn(&[K]) -> QueryBuilder<Sqlite>,
) -> Result<Vec<SqliteRow>, StoreError> {
    let mut rows = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(IN_LIST) {
        rows.extend(build(chunk).build().fetch_all(reads.connection()).await?);
    }
    Ok(rows)
}

/// The rows of `head`, the keys as an `IN (` list, and `tail`, for each chunk of `keys`, in
/// chunk order. Each chunk is ordered by the tail alone.
pub(crate) async fn rows<K: Key>(
    reads: &mut impl Reads,
    head: &str,
    keys: &[K],
    tail: &str,
) -> Result<Vec<SqliteRow>, StoreError> {
    rows_by(reads, keys, |chunk| in_list(head, chunk, tail)).await
}

/// How many rows `head`, the keys as an `IN (` list, and `tail` changed, over every chunk of
/// `keys`.
pub(crate) async fn execute<K: Key>(
    write: &mut Write,
    head: &str,
    keys: &[K],
    tail: &str,
) -> Result<u64, StoreError> {
    let mut changed = 0;
    for chunk in keys.chunks(IN_LIST) {
        changed += in_list(head, chunk, tail)
            .build()
            .execute(write.connection())
            .await?
            .rows_affected();
    }
    Ok(changed)
}
