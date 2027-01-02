//! Address books kept in step with the server that has them ([`Books`]): its cards into the
//! contacts table, and what is edited here back.
//!
//! A card's addresses become contacts under [`Origin::Book`] with the card's name. An address
//! the user added by hand keeps their entry; an address a card no longer lists is handed back to
//! the mail history that knew it, or forgotten if that history is empty.
//!
//! A `KIND:group` card becomes a [`mail_store::contact::Group`], and any other card a person's
//! [`mail_store::contact::Card`] kept whole, each known by the card's URL and gone when the card
//! goes. Each keeps the etag it was fetched under and the text it came as, so one the server
//! lists under the etag held is not fetched again. Then every group and every person's card of
//! the book edited here ([`mail_store::contact::Edit::Edited`]) is written back, every card made
//! here for it ([`mail_store::contact::Edit::New`]) is created, and last every card deleted here
//! is deleted there ([`write_back`]).
//!
//! The store is not held across a request: each batch of cards is fetched, then written in one
//! transaction.

mod group;
mod person;
mod write_back;

pub use group::group_card;
pub use write_back::Unwritten;

use crate::runtime::RuntimeError;
use group::put_group;
use mail_backends::{Books, CardCopy, How};
use mail_store::contact::{self, AddressBook, Card, CardId, Gone, GroupId, Home, Origin};
use mail_store::{Store, Write};
use person::put_person;
use std::collections::{BTreeMap, BTreeSet};

/// How many cards are asked for at once.
const BATCH: usize = 50;

/// What one sync did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    /// Cards added or changed.
    pub changed: usize,
    /// Cards that went.
    pub removed: usize,
    pub how: How,
    /// Groups and people's cards made, edited or deleted here that the server now has so.
    pub written: usize,
    /// Groups and people's cards edited here that were not written, and why. Each stays edited,
    /// and the next sync tries again.
    pub unwritten: Vec<Unwritten>,
}

/// Sync `book` with `server`, and store where it got to.
pub async fn sync(
    server: &dyn Books,
    store: &Store,
    mut book: AddressBook,
) -> Result<Synced, RuntimeError> {
    // Whatever serves the book: this is what the contacts it brought are stored under.
    let source = format!("carddav:{}", book.url);
    let etags = held_etags(&mut store.read().await?, &book.url).await?;
    let listing = server.changes(&book.url, book.token.as_deref()).await?;

    // An unreadable member is still there, so a complete listing does not drop it.
    let listed: BTreeSet<&String> = listing
        .members
        .iter()
        .map(|(at, _)| at)
        .chain(&listing.unreadable)
        .collect();
    // One the server does not have yet is not one its listing can have dropped: a card made
    // again where one was deleted is not taken away by the news of that deletion.
    let unsent: BTreeSet<String> = contact::cards_in_book(&mut store.read().await?, &book.url)
        .await?
        .into_iter()
        .filter(|card| card.home.is_unsent())
        .map(|card| card.id.0)
        .collect();
    let removed: Vec<String> = listing
        .removed
        .iter()
        .chain(
            etags
                .keys()
                .filter(|at| listing.complete && !listed.contains(at)),
        )
        .filter(|at| !unsent.contains(*at))
        .cloned()
        .collect();
    let changed: Vec<String> = listing
        .members
        .iter()
        .filter(|(at, etag)| match (etags.get(at), etag) {
            (Some(Some(held)), Some(etag)) => held != etag,
            _ => true,
        })
        .map(|(at, _)| at.clone())
        .collect();

    let mut write = store.write().await?;
    contact::put_book(&mut write, &book).await?;
    let mut gone = drop_cards(&mut write, &book.url, &source, &removed).await?;
    write.commit().await?;

    let mut fetched = 0;
    for batch in changed.chunks(BATCH) {
        let cards = server.cards(&book.url, batch).await?;
        let mut write = store.write().await?;
        let (kept, went) = put_cards(&mut write, &book.url, &source, cards).await?;
        write.commit().await?;
        fetched += kept;
        gone += went;
    }

    // A token past an unreadable member would never ask about it again.
    if listing.unreadable.is_empty() {
        let mut write = store.write().await?;
        let (from, to) = (book.token.as_deref(), listing.token.as_deref());
        contact::advance_book_token(&mut write, &book.url, from, to).await?;
        write.commit().await?;
    }
    // A book only read is never written to. Deletions go last, after what a merge put into
    // another card.
    let (written, unwritten) = match book.read_only {
        true => (0, Vec::new()),
        false => {
            let (written, mut unwritten) = write_back::write_back(server, store, &book.url).await?;
            let (deleted, kept) = write_back::delete_back(server, store, &mut book).await?;
            unwritten.extend(kept);
            (written + deleted, unwritten)
        }
    };
    Ok(Synced {
        changed: fetched,
        removed: gone,
        how: listing.how,
        written,
        unwritten,
    })
}

/// The etag each card or group of the book at `url` was fetched under, by its URL: none for one
/// held without.
async fn held_etags(
    reads: &mut impl mail_store::Reads,
    url: &str,
) -> Result<BTreeMap<String, Option<String>>, RuntimeError> {
    let groups = contact::groups(reads)
        .await?
        .into_iter()
        .filter(|group| group.home.book() == Some(url))
        .map(|group| (group.id.0, group.etag));
    Ok(contact::cards_in_book(reads, url)
        .await?
        .into_iter()
        .map(|card| (card.id.0, card.etag))
        .chain(groups)
        .collect())
}

/// Forget the cards at `hrefs`, whatever they were, and let go of the addresses they listed. How
/// many were there.
pub(crate) async fn drop_cards(
    write: &mut Write,
    url: &str,
    source: &str,
    hrefs: &[String],
) -> Result<usize, RuntimeError> {
    let mut gone = 0;
    let mut lost: Vec<String> = Vec::new();
    for href in hrefs {
        // Gone from the server by someone else's hand: there is no deletion left to send.
        contact::remove_gone(write, href).await?;
        let id = CardId(href.clone());
        let listed = contact::card(write, &id).await?.map(|card| card.addresses);
        let group = contact::remove_group(write, &GroupId(href.clone())).await?;
        let person = contact::remove_card(write, &id).await?;
        // What was merged into it and not yet taken by the server went with it.
        contact::drop_into(write, &id).await?;
        if group || person {
            gone += 1;
        }
        lost.extend(listed.into_iter().flatten());
    }
    release(write, url, source, &lost).await?;
    Ok(gone)
}

/// Store the cards a multiget brought: each as a group or a person's card, its addresses as
/// contacts with its name, and the addresses it used to list and no longer does are let go of.
/// How many were stored, and how many were gone from the server by then.
async fn put_cards(
    write: &mut Write,
    url: &str,
    source: &str,
    cards: Vec<CardCopy>,
) -> Result<(usize, usize), RuntimeError> {
    let mut kept = 0;
    let mut lost: Vec<String> = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    let deleted: BTreeSet<String> = contact::gone(write, url)
        .await?
        .into_iter()
        .map(|gone| gone.href)
        .collect();
    for card in cards {
        // Deleted here and not yet there: the server's copy does not bring it back.
        if card.text.is_some() && deleted.contains(&card.url) {
            continue;
        }
        // An empty etag is none: it would match whatever is there.
        let etag = card.etag.filter(|etag| !etag.is_empty());
        match card.text {
            Some(data) => {
                lost.extend(put_card(write, url, source, &card.url, etag, &data).await?);
                kept += 1;
            }
            // Gone between the listing and the fetch.
            None => gone.push(card.url),
        }
    }
    let went = drop_cards(write, url, source, &gone).await?;
    release(write, url, source, &lost).await?;
    Ok((kept, went))
}

/// Store one card: a group, or a person's card whose addresses become contacts with its name.
/// The addresses it listed before and no longer does.
async fn put_card(
    write: &mut Write,
    url: &str,
    source: &str,
    href: &str,
    etag: Option<String>,
    data: &str,
) -> Result<Vec<String>, RuntimeError> {
    let card = mail_domain::pim::vcard::parse(data).into_iter().next();
    let name = card.as_ref().and_then(|c| c.display_name());
    put_group(
        write,
        url,
        href,
        etag.clone(),
        card.as_ref(),
        name.as_deref(),
        data,
    )
    .await?;
    let before = put_person(write, url, href, etag, card.as_ref(), data).await?;
    // A card that does not parse lists nobody, and a group lists no one of its own.
    let addresses = card
        .as_ref()
        .filter(|c| !c.is_group())
        .map_or_else(Default::default, mail_domain::pim::Card::addresses);
    for address in &addresses {
        let theirs = contact::get(write, address).await?;
        // Typed by the user: theirs to keep, whatever an address book says.
        if theirs.is_some_and(|c| c.origin == Origin::Manual) {
            continue;
        }
        contact::put(
            write,
            address,
            name.as_deref(),
            &Origin::Book(source.to_owned()),
        )
        .await?;
    }
    Ok(before
        .into_iter()
        .filter(|address| !addresses.contains(address))
        .collect())
}

/// `card` of the book at `url`, made a card made here: no longer the book's, its addresses the
/// person's own entries. A card made here under the same `UID` is left as it is. The cards
/// merged into it whose deletion its server was still to be told of come back to theirs
/// ([`contact::drop_into`]); those are returned.
pub(crate) async fn make_local(
    write: &mut Write,
    url: &str,
    card: Card,
) -> Result<Vec<Gone>, RuntimeError> {
    let from = Origin::Book(format!("carddav:{url}"));
    let uid = card
        .uid
        .clone()
        .unwrap_or_else(|| format!("urn:uuid:{}", uuid::Uuid::new_v4()));
    let id = match contact::card(write, &CardId::local(&uid)).await? {
        Some(_) => CardId::local(&format!("urn:uuid:{}", uuid::Uuid::new_v4())),
        None => CardId::local(&uid),
    };
    let back = contact::drop_into(write, &card.id).await?;
    contact::remove_card(write, &card.id).await?;
    for address in &card.addresses {
        let held = contact::get(write, address).await?;
        if held.is_some_and(|held| held.origin == from) {
            contact::put(write, address, None, &Origin::Manual).await?;
        }
    }
    contact::put_card(
        write,
        &Card {
            id,
            uid: Some(uid),
            etag: None,
            home: Home::Local,
            ..card
        },
    )
    .await?;
    Ok(back)
}

/// Let go of `lost`, which cards of this book no longer list: unless another card of the book
/// still does, an entry this book owns goes back to its mail history, or away if it has none.
async fn release(
    write: &mut Write,
    url: &str,
    source: &str,
    lost: &[String],
) -> Result<(), RuntimeError> {
    if lost.is_empty() {
        return Ok(());
    }
    let listed: BTreeSet<String> = contact::cards_in_book(write, url)
        .await?
        .into_iter()
        .flat_map(|card| card.addresses)
        .collect();
    for address in lost.iter().filter(|address| !listed.contains(*address)) {
        let Some(held) = contact::get(write, address).await? else {
            continue;
        };
        if held.origin != Origin::Book(source.to_owned()) {
            continue;
        }
        if held.written.count == 0 && held.received.count == 0 {
            contact::remove(write, address).await?;
        } else {
            contact::put(write, address, None, &Origin::History).await?;
        }
    }
    Ok(())
}
