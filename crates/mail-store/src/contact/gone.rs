//! Cards deleted here that their server still has, each waiting for the sync that deletes it
//! there.

use sqlx::Row;

use super::CardId;
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const LIST: &str = include_str!("../../sql/contact/gone_list.sql");
const UPSERT: &str = include_str!("../../sql/contact/gone_upsert.sql");
const REMOVE: &str = include_str!("../../sql/contact/gone_remove.sql");
const INTO: &str = include_str!("../../sql/contact/gone_into.sql");
const SETTLE: &str = include_str!("../../sql/contact/gone_settle.sql");

/// One deletion owed to a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gone {
    /// The card's URL.
    pub href: String,
    /// The address book it is in.
    pub book: String,
    /// What it was listed by, to say which one a server would not delete.
    pub name: String,
    /// The etag it was last seen under, sent as `If-Match`: a card changed there since is not
    /// deleted.
    pub etag: Option<String>,
    /// The card this one was merged into, while its server has yet to take the merge: this one is
    /// not deleted until it has ([`settle_into`]), and comes back if that card goes first
    /// ([`drop_into`]).
    pub into: Option<CardId>,
}

/// Every deletion owed to the book at `url`.
pub async fn gone(reads: &mut impl Reads, url: &str) -> Result<Vec<Gone>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(url)
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(read).collect()
}

/// Every deletion waiting for the server of `card` to take what was merged into it.
pub async fn gone_into(reads: &mut impl Reads, card: &CardId) -> Result<Vec<Gone>, StoreError> {
    let rows = sqlx::query(INTO)
        .bind(&card.0)
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(read).collect()
}

fn read(row: &sqlx::sqlite::SqliteRow) -> Result<Gone, StoreError> {
    Ok(Gone {
        href: row.try_get("href")?,
        book: row.try_get("book")?,
        name: row.try_get("name")?,
        etag: row.try_get("etag")?,
        into: row.try_get::<Option<String>, _>("into_card")?.map(CardId),
    })
}

/// The deletions waiting on `card` wait no longer: its server has what was merged into it, or the
/// person deleted it.
pub async fn settle_into(write: &mut Write, card: &CardId) -> Result<(), StoreError> {
    let done = sqlx::query(SETTLE)
        .bind(&card.0)
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::CONTACTS);
    }
    Ok(())
}

/// `card` is gone, or no longer holds what was merged into it, and its server never took that:
/// the deletions waiting on it are owed no longer, and their books are listed whole at the next
/// sync, which brings those cards back. The deletions dropped.
pub async fn drop_into(write: &mut Write, card: &CardId) -> Result<Vec<Gone>, StoreError> {
    let owed = gone_into(write, card).await?;
    for gone in &owed {
        remove_gone(write, &gone.href).await?;
        super::set_book_token(write, &gone.book, None).await?;
    }
    Ok(owed)
}

/// Owe a deletion. [`StoreError::Conflict`] when its address book does not exist.
pub async fn put_gone(write: &mut Write, gone: &Gone) -> Result<(), StoreError> {
    sqlx::query(UPSERT)
        .bind(&gone.href)
        .bind(&gone.book)
        .bind(&gone.name)
        .bind(&gone.etag)
        .bind(gone.into.as_ref().map(|id| id.0.as_str()))
        .execute(write.connection())
        .await?;
    write.touch(Areas::CONTACTS);
    Ok(())
}

/// Owe the deletion of the card at `href` no longer. Whether one was owed.
pub async fn remove_gone(write: &mut Write, href: &str) -> Result<bool, StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(href)
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::CONTACTS);
    Ok(true)
}
