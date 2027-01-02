//! The address book the composer completes from, and the people behind it: the tables `contact`,
//! `contact_key` and `contact_sent` (what mail teaches about an address), `address_book`, `card`,
//! `card_address`, `card_group`, `card_group_member` (CardDAV books and the cards and groups in
//! them, or made here), `card_gone` and `vip`.
//!
//! What a message or a submission teaches, how an entry ranks and which entries a typed prefix
//! finds are `mail_logic::contact::learn`'s. This module reads the rows those rules need, calls
//! them and writes what they say. A completion is a range scan of `contact_key`, never a scan of
//! every contact.
//!
//! Every write here touches [`Areas::CONTACTS`].

use jiff::Timestamp;
use mail_domain::{AccountId, MailboxRole, MessageId};
use mail_logic::contact::learn::{self, NameRank, Needle, Row, Seen, Submission};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row as _, Sqlite};

use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

mod book;
mod card;
mod gone;
mod group;
mod source;
#[cfg(test)]
mod tests;
mod vip;

pub use book::{
    AddressBook, advance_book_token, book, book_for_new, books, put_book, remove_book,
    set_book_token,
};
pub use card::{Card, CardId, card, card_of, cards, cards_in_book, put_card, remove_card};
pub use gone::{Gone, drop_into, gone, gone_into, put_gone, remove_gone, settle_into};
pub use group::{Group, GroupId, group, groups, put_group, remove_group};
pub use mail_logic::contact::{Contact, Kind, Origin, Tally};
pub use source::{
    Failure, Source, SourceKind, claim_source, forgive_sources, put_source, remove_source, source,
    source_ran, sources,
};
pub use vip::{Vip, put_vip, remove_vip, vips};

const GET: &str = include_str!("../sql/contact/get.sql");
const LIST: &str = include_str!("../sql/contact/list.sql");
const SUGGEST: &str = include_str!("../sql/contact/suggest.sql");
const SUGGEST_ALL: &str = include_str!("../sql/contact/suggest_all.sql");
const UPSERT: &str = include_str!("../sql/contact/upsert.sql");
const REMOVE: &str = include_str!("../sql/contact/remove.sql");
const DISMISSED: &str = include_str!("../sql/contact/dismissed.sql");
const KEYS_DELETE: &str = include_str!("../sql/contact/keys_delete.sql");
const SENT_TAKE: &str = include_str!("../sql/contact/sent_take.sql");
const SENT_KEEP: &str = include_str!("../sql/contact/sent_keep.sql");
const SENT_TRIM: &str = include_str!("../sql/contact/sent_trim.sql");
const COUNTED_MARK: &str = include_str!("../sql/contact/counted_mark.sql");

/// How many rows of the best-first order a completion reads at a time, to stop once it has `k`
/// that are offered.
const PAGE: i64 = 64;

/// How many rows a batched insert binds at once (SQLite binds at most 32766 values).
const BATCH: usize = 500;

/// Whether a synced card or group holds a change the server has not been sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// As the server last sent it, or as it last accepted it.
    Synced,
    /// Edited here: the next sync of its book writes it back, and until then a newer card from
    /// the server does not overwrite the edit.
    Edited,
    /// Edited here and refused for good: not sent again until the server's card changes or it is
    /// edited again.
    Refused,
    /// Made here and not on the server yet: the next sync of its book creates it. Only a
    /// person's card is ever this.
    New,
}

/// Where a card or a group lives, which decides where an edit goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Home {
    /// Made or imported here. Only ever here, and in an export.
    Local,
    /// A card of a synced CardDAV address book.
    Book {
        /// The collection's URL: the [`AddressBook`] it syncs with.
        url: String,
        /// The card's URL, resolved against the collection's.
        href: String,
        edit: Edit,
    },
}

impl Home {
    /// The address book this lives in, `None` for a local one.
    pub fn book(&self) -> Option<&str> {
        match self {
            Home::Local => None,
            Home::Book { url, .. } => Some(url.as_str()),
        }
    }

    /// Whether this is a synced card or group holding a change the server has not been sent.
    pub fn is_edited(&self) -> bool {
        matches!(
            self,
            Home::Book {
                edit: Edit::Edited | Edit::New,
                ..
            }
        )
    }

    /// Whether this is a card its book's server does not have yet.
    pub fn is_unsent(&self) -> bool {
        matches!(
            self,
            Home::Book {
                edit: Edit::New,
                ..
            }
        )
    }

    /// This after a change made here: marked edited, except that a card the server does not
    /// have yet is still to be created.
    #[must_use]
    pub fn changed(self) -> Home {
        if self.is_unsent() {
            self
        } else {
            self.marked(Edit::Edited)
        }
    }

    /// This with its change marked as `edit`; a local one is left as it is.
    #[must_use]
    pub fn marked(self, edit: Edit) -> Home {
        match self {
            Home::Book { url, href, .. } => Home::Book { url, href, edit },
            local => local,
        }
    }

    /// The columns `book`, `href` and `edit`.
    fn columns(&self) -> (Option<&str>, Option<&str>, Option<&'static str>) {
        match self {
            Home::Local => (None, None, None),
            Home::Book { url, href, edit } => {
                let word = match edit {
                    // Kept as an edit, with the card's `unsent` column beside it.
                    Edit::New => Edit::Edited.word(),
                    Edit::Synced | Edit::Edited | Edit::Refused => edit.word(),
                };
                (Some(url.as_str()), Some(href.as_str()), Some(word))
            }
        }
    }

    /// A home read back from its columns, which the schema keeps all present or all absent.
    fn from_columns(
        what: &'static str,
        book: Option<String>,
        href: Option<String>,
        edit: Option<String>,
    ) -> Result<Home, StoreError> {
        match (book, href, edit) {
            (None, None, None) => Ok(Home::Local),
            (Some(url), Some(href), Some(edit)) => Ok(Home::Book {
                url,
                href,
                edit: Edit::from_word(&edit).map_err(unreadable(what))?,
            }),
            _ => Err(StoreError::Unreadable {
                what,
                why: codec::DecodeError::Word {
                    kind: "home",
                    word: "a book, a href and an edit state that do not come together".to_owned(),
                },
            }),
        }
    }
}

/// The contact at this address, in any case; `None` when there is none or it is not an address.
pub async fn get(reads: &mut impl Reads, address: &str) -> Result<Option<Contact>, StoreError> {
    let Some(address) = learn::normalise(address) else {
        return Ok(None);
    };
    Ok(row(reads, &address).await?.map(|row| row.contact))
}

/// Every contact, hidden ones included, best first: for export and for the book's own list.
pub async fn list(reads: &mut impl Reads) -> Result<Vec<Contact>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    rows.iter()
        .map(|row| row_of(row).map(|row| row.contact))
        .collect()
}

/// Completion: the best `k` contacts with a word beginning with `typed`, best first, and only
/// those [`Contact::offered`]. Candidates come from a range scan of `contact_key`.
pub async fn suggest(
    reads: &mut impl Reads,
    typed: &str,
    k: usize,
) -> Result<Vec<Contact>, StoreError> {
    let mut found = Vec::new();
    if k == 0 {
        return Ok(found);
    }
    let needle = Needle::new(typed);
    let mut offset = 0_i64;
    loop {
        let rows = match needle.narrow() {
            None => {
                sqlx::query(SUGGEST_ALL)
                    .bind(PAGE)
                    .bind(offset)
                    .fetch_all(reads.connection())
                    .await?
            }
            Some((raw, word)) => {
                sqlx::query(SUGGEST)
                    .bind(&raw)
                    .bind(prefix_end(&raw))
                    .bind(&word)
                    .bind(prefix_end(&word))
                    .bind(PAGE)
                    .bind(offset)
                    .fetch_all(reads.connection())
                    .await?
            }
        };
        for stored in &rows {
            let row = row_of(stored)?;
            let dismissed = row.dismissed_at.is_some();
            let contact = row.contact;
            if needle.matches(&learn::keys(&contact)) && contact.offered() && !dismissed {
                found.push(contact);
                if found.len() == k {
                    return Ok(found);
                }
            }
        }
        if rows.len() < usize::try_from(PAGE).unwrap_or(usize::MAX) {
            return Ok(found);
        }
        offset += PAGE;
    }
}

/// Adds or edits an entry by hand, or from an address book, and returns it as stored. A name
/// given is kept against whatever mail says later. [`StoreError::Conflict`] for something that is
/// no address.
pub async fn put(
    write: &mut Write,
    address: &str,
    name: Option<&str>,
    origin: &Origin,
) -> Result<Contact, StoreError> {
    let address = learn::normalise(address).ok_or_else(|| StoreError::Conflict {
        why: format!("{address:?} is not an address"),
    })?;
    let before = row(write, &address).await?;
    let keys = before.as_ref().map(|row| learn::key_words(&row.contact));
    let given = learn::given(before.unwrap_or_else(|| Row::new(&address)), name, origin);
    save(write, &given, keys).await?;
    write.touch(Areas::CONTACTS);
    Ok(given.contact)
}

/// Forgets an entry; mail arriving later may teach it again. Whether there was one.
pub async fn remove(write: &mut Write, address: &str) -> Result<bool, StoreError> {
    let Some(address) = learn::normalise(address) else {
        return Ok(false);
    };
    let done = sqlx::query(REMOVE)
        .bind(&address)
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::CONTACTS);
    Ok(true)
}

/// Take `address` out of what [`suggest`] offers, from `at` until it is written to after that.
/// The entry and any card listing it stay. Whether there was an entry.
pub async fn dismiss(write: &mut Write, address: &str, at: Timestamp) -> Result<bool, StoreError> {
    set_dismissed(write, address, Some(at)).await
}

/// Offer `address` again: Undo of [`dismiss`], and what adding it by hand does. Whether there
/// was an entry.
pub async fn restore(write: &mut Write, address: &str) -> Result<bool, StoreError> {
    set_dismissed(write, address, None).await
}

async fn set_dismissed(
    write: &mut Write,
    address: &str,
    at: Option<Timestamp>,
) -> Result<bool, StoreError> {
    let Some(address) = learn::normalise(address) else {
        return Ok(false);
    };
    let Some(mut held) = row(write, &address).await? else {
        return Ok(false);
    };
    if held.dismissed_at != at {
        held.dismissed_at = at;
        let keys = learn::key_words(&held.contact);
        save(write, &held, Some(keys)).await?;
        write.touch(Areas::CONTACTS);
    }
    Ok(true)
}

/// Every address taken out of the suggestions.
pub async fn dismissed(reads: &mut impl Reads) -> Result<Vec<String>, StoreError> {
    let rows = sqlx::query(DISMISSED).fetch_all(reads.connection()).await?;
    rows.iter()
        .map(|row| row.try_get("address").map_err(StoreError::from))
        .collect()
}

/// What an ingested message teaches the book, once per message: the message is marked counted
/// (`message.contacts_counted`) and, when it was not before and is not spam or a draft, what it
/// says is learned from `account`'s side. Whether the message was counted now. The message lane
/// calls this when it stores a message that has a sender, in the same transaction; a message
/// that is not stored, or was counted already, teaches nothing.
pub async fn learn_message(
    write: &mut Write,
    account: &AccountId,
    message: MessageId,
    seen: &Seen<'_>,
) -> Result<bool, StoreError> {
    if !learn::counts(seen.mailbox) {
        return Ok(false);
    }
    let first = sqlx::query(COUNTED_MARK)
        .bind(codec::id_blob(message.as_uuid()))
        .execute(write.connection())
        .await?;
    if first.rows_affected() == 0 {
        return Ok(false);
    }
    learn_seen(write, account, seen).await?;
    Ok(true)
}

/// What a message teaches the book, with no memory of having seen it: for a caller that has
/// already decided it is the first sighting. The Sent copy of a submission already counted is
/// recognised by its fingerprint and keeps only the `Own` event.
pub async fn learn_seen(
    write: &mut Write,
    account: &AccountId,
    seen: &Seen<'_>,
) -> Result<(), StoreError> {
    let mut events = learn::events(seen);
    if seen.mailbox == MailboxRole::Sent
        && take_print(write, &learn::fingerprint([seen.to, seen.cc], seen.subject)).await?
    {
        events.retain(|(_, event)| *event == learn::Event::Own);
    }
    hear(write, account, &events).await
}

/// What a submission the outbox confirmed teaches: its recipients were written to, under the
/// names the user gave them. `draft` is its recipients and subject while the draft still exists,
/// else the envelope's `rcpt_to` stands in. Its fingerprint is kept so the Sent copy, when it
/// arrives, is not counted again; the newest [`learn::SENT_KEPT`] are kept.
pub async fn learn_submission(
    write: &mut Write,
    account: &AccountId,
    draft: Option<Submission<'_>>,
    mail_from: &str,
    rcpt_to: &[String],
    at: Timestamp,
) -> Result<(), StoreError> {
    let (print, events) = learn::submitted(draft, mail_from, rcpt_to, at);
    sqlx::query(SENT_KEEP)
        .bind(&print)
        .bind(codec::millis(at))
        .execute(write.connection())
        .await?;
    sqlx::query(SENT_TRIM)
        .bind(i64::try_from(learn::SENT_KEPT).unwrap_or(i64::MAX))
        .execute(write.connection())
        .await?;
    hear(write, account, &events).await
}

/// Forgets one remembered submission with this fingerprint. Whether there was one.
async fn take_print(write: &mut Write, print: &str) -> Result<bool, StoreError> {
    let done = sqlx::query(SENT_TAKE)
        .bind(print)
        .execute(write.connection())
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Applies each event to its address's entry.
async fn hear(
    write: &mut Write,
    account: &AccountId,
    events: &[(String, learn::Event)],
) -> Result<(), StoreError> {
    for (address, event) in events {
        let before = row(write, address).await?;
        let keys = before.as_ref().map(|row| learn::key_words(&row.contact));
        let heard = learn::apply(
            before.unwrap_or_else(|| Row::new(address)),
            Some(account.clone()),
            event,
        );
        save(write, &heard, keys).await?;
    }
    if !events.is_empty() {
        write.touch(Areas::CONTACTS);
    }
    Ok(())
}

/// The entry for a normalised address, with what ranking and naming need beside it.
async fn row(reads: &mut impl Reads, address: &str) -> Result<Option<Row>, StoreError> {
    let stored = sqlx::query(GET)
        .bind(address)
        .fetch_optional(reads.connection())
        .await?;
    stored.as_ref().map(row_of).transpose()
}

/// Writes an entry, and its keys when they are not the ones it had (`before`, `None` for a new
/// entry).
async fn save(write: &mut Write, row: &Row, before: Option<Vec<String>>) -> Result<(), StoreError> {
    let contact = &row.contact;
    let (origin, source) = codec::origin_columns(&contact.origin);
    sqlx::query(UPSERT)
        .bind(&contact.address)
        .bind(&contact.name)
        .bind(row.name_rank.word())
        .bind(row.name_at.map(codec::millis))
        .bind(i64::from(contact.written.count))
        .bind(contact.written.last.map(codec::millis))
        .bind(i64::from(contact.received.count))
        .bind(contact.received.last.map(codec::millis))
        .bind(row.score)
        .bind(contact.kind.word())
        .bind(origin)
        .bind(source)
        .bind(contact.account.as_ref().map(AccountId::as_str))
        .bind(row.dismissed_at.map(codec::millis))
        .execute(write.connection())
        .await?;
    let keys = learn::key_words(contact);
    if before.as_ref() != Some(&keys) {
        sqlx::query(KEYS_DELETE)
            .bind(&contact.address)
            .execute(write.connection())
            .await?;
        for chunk in keys.chunks(BATCH) {
            let mut insert = QueryBuilder::<Sqlite>::new("INSERT INTO contact_key (key, address) ");
            insert.push_values(chunk, |mut values, key| {
                values.push_bind(key).push_bind(&contact.address);
            });
            insert.build().execute(write.connection()).await?;
        }
    }
    Ok(())
}

/// The smallest string past every string that begins with `prefix`.
fn prefix_end(prefix: &str) -> String {
    format!("{prefix}\u{10FFFF}")
}

fn row_of(stored: &SqliteRow) -> Result<Row, StoreError> {
    let what = "contact";
    let count = |column: &str| -> Result<u32, StoreError> {
        // A count past `u32::MAX` only means "a lot", and a negative one is not one: neither
        // loses anything a ranking reads.
        Ok(u32::try_from(stored.try_get::<i64, _>(column)?.max(0)).unwrap_or(u32::MAX))
    };
    let when = |column: &str| -> Result<Option<Timestamp>, StoreError> {
        codec::instant_opt(stored.try_get(column)?).map_err(unreadable(what))
    };
    Ok(Row {
        contact: Contact {
            address: stored.try_get("address")?,
            name: stored.try_get("name")?,
            written: Tally {
                count: count("written_count")?,
                last: when("written_last")?,
            },
            received: Tally {
                count: count("received_count")?,
                last: when("received_last")?,
            },
            account: stored
                .try_get::<Option<String>, _>("account")?
                .map(|text| codec::account_from(&text))
                .transpose()
                .map_err(unreadable(what))?,
            origin: codec::origin_from(
                &stored.try_get::<String, _>("origin")?,
                stored.try_get("origin_book")?,
            )
            .map_err(unreadable(what))?,
            kind: Kind::from_word(&stored.try_get::<String, _>("kind")?)
                .map_err(unreadable(what))?,
        },
        score: stored.try_get("score")?,
        name_rank: NameRank::from_word(&stored.try_get::<String, _>("name_rank")?)
            .map_err(unreadable(what))?,
        name_at: when("name_at")?,
        dismissed_at: when("dismissed_at")?,
    })
}
