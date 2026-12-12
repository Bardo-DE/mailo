//! Bringing one address book's cards into the contacts table.
//!
//! Three ways to learn what changed, best first:
//!
//! 1. `sync-collection` from the stored token (RFC 6578): only what changed, and a 404 for what
//!    went. A server that no longer honours the token (`403`/`409` with `valid-sync-token`, or
//!    any refusal) is asked again from scratch.
//! 2. `sync-collection` with an empty token: every member and a first token.
//! 3. For a server without RFC 6578, a `PROPFIND` of every member's etag, compared with the ones
//!    stored — what changed is what differs, what went is what is no longer listed.
//!
//! The cards that changed are then fetched by `addressbook-multiget`, a batch at a time.
//!
//! A card's addresses become contacts under [`Origin::Book`] with the card's name. An address
//! the user added by hand keeps their entry; an address a card no longer lists is handed back to
//! the mail history that knew it, or forgotten if that history is empty.
//!
//! A `KIND:group` card also becomes a [`Group`], and any other card a person's card kept whole,
//! each known by the card's URL and gone when the card goes. Last, every group and every
//! person's card of the book edited here is written back (`group::write_back`,
//! `person::write_back`).

use super::group::{self, Unwritten, put_group};
use super::person::{self, put_person};
use super::{CardDavFailure, Dav, same};
use crate::runtime::RuntimeError;
use dav_proto::carddav::AddressBookProperties;
use dav_proto::{
    Depth, Multiget, PropertyName, Propfind, ResourceType, SyncChange, SyncCollection, SyncEnd,
    SyncLevel, SyncReport,
};
use mail_store::{AddressBook, BookCard, CardId, GroupId, Origin, Store};
use url::Url;

/// How many cards one `addressbook-multiget` asks for.
const BATCH: usize = 50;

/// What one sync did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    /// Cards added or changed.
    pub changed: usize,
    /// Cards that went.
    pub removed: usize,
    pub how: How,
    /// Groups and people's cards edited here that the server now has.
    pub written: usize,
    /// Groups and people's cards edited here that were not written, and why. Each stays edited,
    /// and the next sync tries again.
    pub unwritten: Vec<Unwritten>,
}

/// Which way the changes were learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// `sync-collection` from the stored token.
    Incremental,
    /// `sync-collection` from nothing.
    Full,
    /// Every etag, compared.
    Etags,
}

/// What the server says the collection holds or changed.
struct Listing {
    /// Members present, with their etags where given.
    members: Vec<(Url, Option<String>)>,
    /// Members the server says went.
    removed: Vec<Url>,
    /// Members the server could not report on this time (a `403` or a server error on their
    /// row). They are neither changed nor gone: the copy held stays, and the token is not moved
    /// on, so that the next sync asks again.
    unreadable: Vec<Url>,
    /// Whether `members` is everything, so anything stored and not listed went too.
    complete: bool,
    token: Option<String>,
    how: How,
}

/// Sync `book` — its `url` the collection's — and store where it got to.
pub async fn sync<S: Store + ?Sized>(
    dav: &Dav,
    store: &S,
    mut book: AddressBook,
) -> Result<Synced, RuntimeError> {
    let collection = Url::parse(&book.url)
        .map_err(|e| CardDavFailure::Malformed(format!("{}: {e}", book.url)))?;
    let source = format!("carddav:{}", book.url);
    let listing = listing(dav, &collection, book.token.as_deref()).await?;

    // An unreadable member is still there, so a complete listing does not drop it.
    let listed: Vec<String> = listing
        .members
        .iter()
        .map(|(u, _)| u.as_str().to_owned())
        .chain(listing.unreadable.iter().map(|u| u.as_str().to_owned()))
        .collect();
    let mut removed: Vec<String> = listing
        .removed
        .iter()
        .map(|u| u.as_str().to_owned())
        .collect();
    if listing.complete {
        removed.extend(
            book.cards
                .keys()
                .filter(|href| !listed.contains(href))
                .cloned(),
        );
    }
    let changed: Vec<Url> = listing
        .members
        .into_iter()
        .filter(|(url, etag)| match (book.cards.get(url.as_str()), etag) {
            (Some(held), Some(etag)) => held.etag != *etag,
            _ => true,
        })
        .map(|(url, _)| url)
        .collect();

    let mut gone = 0;
    for href in &removed {
        if let Some(card) = book.cards.remove(href) {
            for address in &card.addresses {
                release(store, &book, &source, address)?;
            }
            store.delete_group(&GroupId(href.clone()))?;
            store.delete_card(&CardId(href.clone()))?;
            gone += 1;
        }
    }

    let mut fetched = 0;
    for batch in changed.chunks(BATCH) {
        for (href, etag, data) in multiget(dav, &collection, batch).await? {
            match data {
                Some(data) => {
                    put_card(store, &mut book, &source, href.as_str(), etag, data)?;
                    fetched += 1;
                }
                // Gone between the listing and the fetch.
                None => {
                    if let Some(card) = book.cards.remove(href.as_str()) {
                        for address in &card.addresses {
                            release(store, &book, &source, address)?;
                        }
                        store.delete_group(&GroupId(href.as_str().to_owned()))?;
                        store.delete_card(&CardId(href.as_str().to_owned()))?;
                        gone += 1;
                    }
                }
            }
        }
    }

    // A book synced before cards were kept whole lists its cards and the store has none of them:
    // each is read from the text the book holds, once, rather than waiting for the server to
    // change it.
    let kept: std::collections::HashSet<String> = store
        .cards()?
        .into_iter()
        .map(|person| person.id.0)
        .collect();
    for (href, held) in &book.cards {
        if !kept.contains(href) {
            let card = mail_domain::pim::vcard::parse(&held.vcard)
                .into_iter()
                .next();
            put_person(store, &book.url, href, card.as_ref(), &held.vcard)?;
        }
    }

    // A token past an unreadable member would never ask about it again.
    if listing.unreadable.is_empty() {
        book.token = listing.token;
    }
    store.put_address_book(&book)?;
    let (mut written, mut unwritten) = group::write_back(dav, store, &mut book).await?;
    let (people, unsent) = person::write_back(dav, store, &mut book).await?;
    written += people;
    unwritten.extend(unsent);
    store.put_address_book(&book)?;
    Ok(Synced {
        changed: fetched,
        removed: gone,
        how: listing.how,
        written,
        unwritten,
    })
}

async fn listing(
    dav: &Dav,
    collection: &Url,
    token: Option<&str>,
) -> Result<Listing, RuntimeError> {
    if let Some(token) = token {
        match report_changes(dav, collection, Some(token)).await {
            Ok(listing) => return Ok(listing),
            // The token is no longer good, or the server stopped offering sync: start over.
            Err(CardDavFailure::Refused { .. }) => {}
            Err(other) => return Err(other.into()),
        }
    }
    match report_changes(dav, collection, None).await {
        Ok(listing) => return Ok(listing),
        Err(CardDavFailure::Refused { .. }) => {}
        Err(other) => return Err(other.into()),
    }
    etags(dav, collection).await.map_err(Into::into)
}

/// What a `sync-collection` report says of one member.
enum Seen {
    /// New or changed, with its etag where given.
    Present(Option<String>),
    Gone,
    Unreadable,
}

/// A `sync-collection` report from `token`, or from nothing.
///
/// A server may answer only a first part of the changes and say so with a `507` for the
/// collection itself (RFC 6578 §3.6), along with a token to go on from. The report is asked
/// again from each such token until a reply is whole; a listing that is cut short and offers no
/// way on is refused, so that the caller asks another way rather than treating a part as all.
async fn report_changes(
    dav: &Dav,
    collection: &Url,
    token: Option<&str>,
) -> Result<Listing, CardDavFailure> {
    let mut members: Vec<(Url, Option<String>)> = Vec::new();
    let mut removed: Vec<Url> = Vec::new();
    let mut unreadable: Vec<Url> = Vec::new();
    let mut from = token.map(str::to_owned);
    let next = loop {
        let mut asked = SyncCollection::new(collection.as_str())
            .level(SyncLevel::One)
            .property(PropertyName::GETETAG);
        if let Some(from) = &from {
            asked = asked.token(from.as_str());
        }
        let (url, reply) = dav
            .multistatus(asked.build(), collection, "sync-collection")
            .await?;
        let report = SyncReport::from(&reply);
        for change in report.changes {
            let (href, how) = match change {
                SyncChange::Changed { href, etag } => (href, Seen::Present(etag.map(String::from))),
                SyncChange::Removed { href } => (href, Seen::Gone),
                SyncChange::Unreadable { href, .. } => (href, Seen::Unreadable),
                _ => continue,
            };
            let href = dav.resolve(&url, &href)?;
            if same(&href, collection) {
                continue;
            }
            // A later part is newer than an earlier one: what it says replaces what was said.
            members.retain(|(held, _)| held != &href);
            removed.retain(|held| held != &href);
            unreadable.retain(|held| held != &href);
            match how {
                Seen::Present(etag) => members.push((href, etag)),
                Seen::Gone => removed.push(href),
                Seen::Unreadable => unreadable.push(href),
            }
        }
        match report.end {
            SyncEnd::Complete(token) => break Some(token.into()),
            SyncEnd::Truncated(next) if from.as_deref() != Some(next.as_str()) => {
                from = Some(next.into());
            }
            // Cut short and no way on: a part is not all.
            SyncEnd::Truncated(_) => return Err(truncated()),
            SyncEnd::NoToken if reply.iter().any(|r| r.status() == Some(507)) => {
                return Err(truncated());
            }
            _ => break None,
        }
    };
    Ok(Listing {
        members,
        removed,
        unreadable,
        complete: token.is_none(),
        token: next,
        how: if token.is_some() {
            How::Incremental
        } else {
            How::Full
        },
    })
}

/// A report cut short that offers no way on.
fn truncated() -> CardDavFailure {
    CardDavFailure::Refused {
        status: 507,
        what: "sync-collection",
    }
}

/// Every member and its etag, for a server without `sync-collection`.
async fn etags(dav: &Dav, collection: &Url) -> Result<Listing, CardDavFailure> {
    let asked = Propfind::new(collection.as_str())
        .depth(Depth::One)
        .properties([PropertyName::GETETAG, PropertyName::RESOURCETYPE])
        .build();
    let (url, reply) = dav
        .multistatus(asked, collection, "the etag PROPFIND")
        .await?;
    let mut members = Vec::new();
    for response in reply.responses() {
        let href = dav.resolve(&url, response.href())?;
        let props = AddressBookProperties::from(response);
        if same(&href, collection) || props.resource_types.contains(&ResourceType::Collection) {
            continue;
        }
        members.push((href, props.etag.map(String::from)));
    }
    Ok(Listing {
        members,
        removed: Vec::new(),
        unreadable: Vec::new(),
        complete: true,
        token: None,
        how: How::Etags,
    })
}

/// The cards at `hrefs`: each with its etag and text, or with no text where the server says it
/// is not there.
async fn multiget(
    dav: &Dav,
    collection: &Url,
    hrefs: &[Url],
) -> Result<Vec<(Url, String, Option<String>)>, CardDavFailure> {
    let asked = Multiget::address_book(collection.as_str())
        .hrefs(hrefs.iter().map(Url::path))
        .build();
    let (url, reply) = dav
        .multistatus(asked, collection, "addressbook-multiget")
        .await?;
    let mut out = Vec::new();
    for response in reply.responses() {
        let href = dav.resolve(&url, response.href())?;
        if response.is_not_found() {
            out.push((href, String::new(), None));
            continue;
        }
        let props = AddressBookProperties::from(response);
        if let Some(data) = props.address_data {
            out.push((
                href,
                // no etag is an empty one, which the next sync fetches again
                props.etag.map(String::from).unwrap_or_default(),
                Some(data),
            ));
        }
    }
    Ok(out)
}

/// Store one card: its addresses become contacts with its name, and addresses it used to list
/// and no longer does are let go of.
fn put_card<S: Store + ?Sized>(
    store: &S,
    book: &mut AddressBook,
    source: &str,
    href: &str,
    etag: String,
    data: String,
) -> Result<(), RuntimeError> {
    let card = mail_domain::pim::vcard::parse(&data).into_iter().next();
    let name = card.as_ref().and_then(|c| c.display_name());
    put_group(store, &book.url, href, card.as_ref(), name.as_deref())?;
    put_person(store, &book.url, href, card.as_ref(), &data)?;
    // A card that does not parse lists nobody.
    let addresses = card
        .as_ref()
        .map_or_else(Default::default, mail_domain::pim::Card::addresses);
    let before = book.cards.remove(href);
    for address in before.iter().flat_map(|c| &c.addresses) {
        if !addresses.contains(address) {
            release(store, book, source, address)?;
        }
    }
    for address in &addresses {
        let theirs = store.contact(address)?;
        // Typed by the user: theirs to keep, whatever an address book says.
        if theirs.is_some_and(|c| c.origin == Origin::Manual) {
            continue;
        }
        store.put_contact(address, name.as_deref(), &Origin::Book(source.to_owned()))?;
    }
    book.cards.insert(
        href.to_owned(),
        BookCard {
            uid: card.and_then(|c| c.uid),
            etag,
            addresses,
            vcard: data,
        },
    );
    Ok(())
}

/// Let go of `address`, which a card of this book no longer lists: unless another card still
/// does, an entry this book owns goes back to its mail history, or away if it has none.
fn release<S: Store + ?Sized>(
    store: &S,
    book: &AddressBook,
    source: &str,
    address: &str,
) -> Result<(), RuntimeError> {
    if book
        .cards
        .values()
        .any(|c| c.addresses.iter().any(|a| a == address))
    {
        return Ok(());
    }
    let Some(contact) = store.contact(address)? else {
        return Ok(());
    };
    if contact.origin != Origin::Book(source.to_owned()) {
        return Ok(());
    }
    if contact.written.count == 0 && contact.received.count == 0 {
        store.delete_contact(address)?;
    } else {
        store.put_contact(address, None, &Origin::History)?;
    }
    Ok(())
}
