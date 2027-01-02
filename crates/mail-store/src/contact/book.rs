//! CardDAV address books: where a book is and where its sync resumes. Its cards and groups are
//! [`super::card`] and [`super::group`] rows that name it.

use mail_domain::AccountId;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, account};

const GET: &str = include_str!("../../sql/contact/book_get.sql");
const LIST: &str = include_str!("../../sql/contact/book_list.sql");
const UPSERT: &str = include_str!("../../sql/contact/book_upsert.sql");
const REMOVE: &str = include_str!("../../sql/contact/book_remove.sql");
const SET_TOKEN: &str = include_str!("../../sql/contact/book_set_token.sql");
const ADVANCE_TOKEN: &str = include_str!("../../sql/contact/book_advance_token.sql");
const FOR_NEW: &str = include_str!("../../sql/contact/book_for_new.sql");

/// One CardDAV address book, and where the last sync of it left off.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AddressBook {
    /// The collection's URL. The key.
    pub url: String,
    /// The RFC 6578 sync token the last sync ended with. `None` before the first, and for a
    /// server that does not offer `sync-collection`, which is synced by etags instead.
    pub token: Option<String>,
    /// The account the book was added under: whose sign-in it presents, or under whose name its
    /// password is kept in the keyring.
    pub account: Option<AccountId>,
    /// The login for a password-protected book. `None` presents the account's own sign-in.
    pub login: Option<String>,
    /// The server's name for the book, where it gave one.
    pub name: Option<String>,
    /// The id of the [`super::Source`] that keeps the book in step. `None` for one nothing does.
    pub source: Option<String>,
    /// Whether the book is only read: a change made to its cards here would never reach the
    /// server, so none is made.
    pub read_only: bool,
}

/// The address book at this URL, if it has been added.
pub async fn book(reads: &mut impl Reads, url: &str) -> Result<Option<AddressBook>, StoreError> {
    let stored = sqlx::query(GET)
        .bind(url)
        .fetch_optional(reads.connection())
        .await?;
    stored.as_ref().map(book_of).transpose()
}

/// Every address book, by URL.
pub async fn books(reads: &mut impl Reads) -> Result<Vec<AddressBook>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    rows.iter().map(book_of).collect()
}

/// The address book a card made here goes to: of the books that can be written to, kept in step
/// by a source that is on, the first of the source added first. `None` when there is none.
pub async fn book_for_new(reads: &mut impl Reads) -> Result<Option<String>, StoreError> {
    let stored = sqlx::query(FOR_NEW)
        .fetch_optional(reads.connection())
        .await?;
    stored
        .map(|row| row.try_get("url").map_err(StoreError::from))
        .transpose()
}

/// Adds an address book, or replaces the token, account and login of the one at its URL.
/// [`StoreError::Conflict`] when the account does not exist.
pub async fn put_book(write: &mut Write, book: &AddressBook) -> Result<(), StoreError> {
    sqlx::query(UPSERT)
        .bind(&book.url)
        .bind(&book.token)
        .bind(book.account.as_ref().map(AccountId::as_str))
        .bind(&book.login)
        .bind(&book.name)
        .bind(&book.source)
        .bind(book.read_only)
        .execute(write.connection())
        .await?;
    write.touch(Areas::CONTACTS);
    Ok(())
}

/// Records where a sync of the book ended. [`StoreError::NotFound`] when there is no such book.
pub async fn set_book_token(
    write: &mut Write,
    url: &str,
    token: Option<&str>,
) -> Result<(), StoreError> {
    let done = sqlx::query(SET_TOKEN)
        .bind(token)
        .bind(url)
        .execute(write.connection())
        .await?;
    account::changed(done, "address book")?;
    write.touch(Areas::CONTACTS);
    Ok(())
}

/// [`set_book_token`] for a sync that listed from `from`: recorded only while the book is still
/// at it, so a token dropped meanwhile, to have the book listed whole again, stays dropped.
pub async fn advance_book_token(
    write: &mut Write,
    url: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<(), StoreError> {
    let done = sqlx::query(ADVANCE_TOKEN)
        .bind(to)
        .bind(url)
        .bind(from)
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::CONTACTS);
    }
    Ok(())
}

/// Forgets an address book, with every card and group that lives in it. The contacts it taught
/// the book stay. Whether there was one.
pub async fn remove_book(write: &mut Write, url: &str) -> Result<bool, StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(url)
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::CONTACTS);
    Ok(true)
}

fn book_of(row: &SqliteRow) -> Result<AddressBook, StoreError> {
    Ok(AddressBook {
        url: row.try_get("url")?,
        token: row.try_get("token")?,
        account: row
            .try_get::<Option<String>, _>("account")?
            .map(|text| codec::account_from(&text))
            .transpose()
            .map_err(unreadable("address book"))?,
        login: row.try_get("login")?,
        name: row.try_get("name")?,
        source: row.try_get("source")?,
        read_only: row.try_get("read_only")?,
    })
}
