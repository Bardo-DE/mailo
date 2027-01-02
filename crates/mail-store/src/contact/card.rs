//! People's cards: a vCard of one person, kept as its text and not read here, with what it is
//! asked by beside it: the name it is listed by and its addresses, so a sender's card can be
//! found by address. A card is made here (no book) or lives in a synced address book.

use std::collections::BTreeMap;

use mail_logic::contact::learn;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};

use super::{BATCH, Edit, Home};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const LIST: &str = include_str!("../../sql/contact/card_list.sql");
const LIST_BOOK: &str = include_str!("../../sql/contact/card_list_book.sql");
const GET: &str = include_str!("../../sql/contact/card_get.sql");
const OF: &str = include_str!("../../sql/contact/card_of.sql");
const ADDRESSES_ALL: &str = include_str!("../../sql/contact/card_addresses_all.sql");
const ADDRESSES_BOOK: &str = include_str!("../../sql/contact/card_addresses_book.sql");
const ADDRESSES: &str = include_str!("../../sql/contact/card_addresses.sql");
const UPSERT: &str = include_str!("../../sql/contact/card_upsert.sql");
const ADDRESSES_DELETE: &str = include_str!("../../sql/contact/card_addresses_delete.sql");
const REMOVE: &str = include_str!("../../sql/contact/card_remove.sql");

/// What a card is known by: a synced card by its URL, one made or imported here by `local:` and
/// its `UID`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CardId(pub String);

impl CardId {
    /// The id of a card made here whose `UID` is `uid`.
    pub fn local(uid: &str) -> Self {
        Self(format!("local:{uid}"))
    }
}

impl std::fmt::Display for CardId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One person's card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: CardId,
    /// What the card is listed by: its formatted name, else its first address.
    pub name: String,
    /// Its addresses, normalised, in the card's order.
    pub addresses: Vec<String>,
    /// The card as its text is kept: a made or imported one as vCard 4.0, a synced one as the
    /// server sent it, whatever its version.
    pub vcard: String,
    /// The card's `UID`, which a group's `MEMBER` may name it by.
    pub uid: Option<String>,
    /// A synced card's etag, compared with the server's to tell whether it changed and sent as
    /// `If-Match` to write it.
    pub etag: Option<String>,
    pub home: Home,
}

/// Every card, by name without regard to ASCII case, then by id.
pub async fn cards(reads: &mut impl Reads) -> Result<Vec<Card>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    let addresses = sqlx::query(ADDRESSES_ALL)
        .fetch_all(reads.connection())
        .await?;
    assemble(&rows, &addresses)
}

/// Every card of one address book, listed as [`cards`] are.
pub async fn cards_in_book(reads: &mut impl Reads, url: &str) -> Result<Vec<Card>, StoreError> {
    let rows = sqlx::query(LIST_BOOK)
        .bind(url)
        .fetch_all(reads.connection())
        .await?;
    let addresses = sqlx::query(ADDRESSES_BOOK)
        .bind(url)
        .fetch_all(reads.connection())
        .await?;
    assemble(&rows, &addresses)
}

/// The card with this id, if there is one.
pub async fn card(reads: &mut impl Reads, id: &CardId) -> Result<Option<Card>, StoreError> {
    let stored = sqlx::query(GET)
        .bind(&id.0)
        .fetch_optional(reads.connection())
        .await?;
    with_addresses(reads, stored.as_ref()).await
}

/// The card listing `address`, in any case: the first by id when several do. `None` when there is
/// none or it is not an address.
pub async fn card_of(reads: &mut impl Reads, address: &str) -> Result<Option<Card>, StoreError> {
    let Some(address) = learn::normalise(address) else {
        return Ok(None);
    };
    let stored = sqlx::query(OF)
        .bind(&address)
        .fetch_optional(reads.connection())
        .await?;
    with_addresses(reads, stored.as_ref()).await
}

/// Adds a card, or replaces the one with its id, addresses and all. [`StoreError::Conflict`] when
/// its address book does not exist.
pub async fn put_card(write: &mut Write, card: &Card) -> Result<(), StoreError> {
    let (book, href, edit) = card.home.columns();
    sqlx::query(UPSERT)
        .bind(&card.id.0)
        .bind(book)
        .bind(href)
        .bind(&card.uid)
        .bind(&card.etag)
        .bind(&card.name)
        .bind(&card.vcard)
        .bind(edit)
        .bind(card.home.is_unsent())
        .execute(write.connection())
        .await?;
    sqlx::query(ADDRESSES_DELETE)
        .bind(&card.id.0)
        .execute(write.connection())
        .await?;
    let numbered: Vec<(i64, &String)> = (0_i64..).zip(&card.addresses).collect();
    for chunk in numbered.chunks(BATCH) {
        let mut insert =
            QueryBuilder::<Sqlite>::new("INSERT INTO card_address (card, position, address) ");
        insert.push_values(chunk, |mut values, (position, address)| {
            values
                .push_bind(&card.id.0)
                .push_bind(*position)
                .push_bind(*address);
        });
        insert.build().execute(write.connection()).await?;
    }
    write.touch(Areas::CONTACTS);
    Ok(())
}

/// Forgets a card; its addresses stay in the book. Whether there was one.
pub async fn remove_card(write: &mut Write, id: &CardId) -> Result<bool, StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(&id.0)
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::CONTACTS);
    Ok(true)
}

/// The card of a row there may be none of, with its addresses read.
async fn with_addresses(
    reads: &mut impl Reads,
    stored: Option<&SqliteRow>,
) -> Result<Option<Card>, StoreError> {
    let Some(stored) = stored else {
        return Ok(None);
    };
    let mut card = card_of_row(stored)?;
    let rows = sqlx::query(ADDRESSES)
        .bind(&card.id.0)
        .fetch_all(reads.connection())
        .await?;
    card.addresses = rows
        .iter()
        .map(|row| row.try_get("address").map_err(StoreError::from))
        .collect::<Result<_, _>>()?;
    Ok(Some(card))
}

/// Cards from their rows, each with its addresses from `addresses` (ordered by card, position).
fn assemble(rows: &[SqliteRow], addresses: &[SqliteRow]) -> Result<Vec<Card>, StoreError> {
    let mut by_card: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in addresses {
        by_card
            .entry(row.try_get("card")?)
            .or_default()
            .push(row.try_get("address")?);
    }
    rows.iter()
        .map(|row| {
            let mut card = card_of_row(row)?;
            // A card with no address rows has no addresses.
            card.addresses = by_card.remove(&card.id.0).unwrap_or_default();
            Ok::<_, StoreError>(card)
        })
        .collect()
}

/// A card without its addresses.
fn card_of_row(row: &SqliteRow) -> Result<Card, StoreError> {
    Ok(Card {
        id: CardId(row.try_get("id")?),
        name: row.try_get("name")?,
        addresses: Vec::new(),
        vcard: row.try_get("vcard")?,
        uid: row.try_get("uid")?,
        etag: row.try_get("etag")?,
        home: {
            let home = Home::from_columns(
                "card",
                row.try_get("book")?,
                row.try_get("href")?,
                row.try_get("edit")?,
            )?;
            match row.try_get("unsent")? {
                true => home.marked(Edit::New),
                false => home,
            }
        },
    })
}
