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
//! A `KIND:group` card becomes a [`mail_store::contact::Group`], and any other card a person's [`mail_store::contact::Card`] kept whole,
//! each known by the card's URL and gone when the card goes. A person's card and a group
//! each keep the etag they were fetched under and the text they came as, so one the server lists
//! under the etag held is not fetched again. Last, every group and every person's card of the book edited here is written back
//! (`group::write_back`, `person::write_back`).
//!
//! The store is not held across a request: each batch of cards is fetched, then written in one
//! transaction.

use super::group::{self, Unwritten, put_group};
use super::person::{self, put_person};
use super::{CardDavFailure, Dav, same};
use crate::runtime::RuntimeError;
use dav_proto::carddav::AddressBookProperties;
use dav_proto::{
    Depth, Multiget, PropertyName, Propfind, ResourceType, SyncChange, SyncCollection, SyncEnd,
    SyncLevel, SyncReport,
};
use mail_store::contact::{self, AddressBook, CardId, GroupId, Origin};
use mail_store::{Store, Write};
use std::collections::{BTreeMap, BTreeSet};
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
pub async fn sync(dav: &Dav, store: &Store, book: AddressBook) -> Result<Synced, RuntimeError> {
    let collection = Url::parse(&book.url)
        .map_err(|e| CardDavFailure::Malformed(format!("{}: {e}", book.url)))?;
    let source = format!("carddav:{}", book.url);
    let etags = held_etags(&mut store.read().await?, &book.url).await?;
    let listing = listing(dav, &collection, book.token.as_deref()).await?;

    // An unreadable member is still there, so a complete listing does not drop it.
    let listed: BTreeSet<&str> = listing
        .members
        .iter()
        .map(|(u, _)| u.as_str())
        .chain(listing.unreadable.iter().map(Url::as_str))
        .collect();
    let removed: Vec<String> = listing
        .removed
        .iter()
        .map(|u| u.as_str().to_owned())
        .chain(
            etags
                .keys()
                .filter(|href| listing.complete && !listed.contains(href.as_str()))
                .cloned(),
        )
        .collect();
    let changed: Vec<Url> = listing
        .members
        .iter()
        .filter(|(url, etag)| match (etags.get(url.as_str()), etag) {
            (Some(Some(held)), Some(etag)) => held != etag,
            _ => true,
        })
        .map(|(url, _)| url.clone())
        .collect();

    let mut write = store.write().await?;
    contact::put_book(&mut write, &book).await?;
    let mut gone = drop_cards(&mut write, &book.url, &source, &removed).await?;
    write.commit().await?;

    let mut fetched = 0;
    for batch in changed.chunks(BATCH) {
        let cards = multiget(dav, &collection, batch).await?;
        let mut write = store.write().await?;
        let (kept, went) = put_cards(&mut write, &book.url, &source, cards).await?;
        write.commit().await?;
        fetched += kept;
        gone += went;
    }

    // A token past an unreadable member would never ask about it again.
    if listing.unreadable.is_empty() {
        let mut write = store.write().await?;
        contact::set_book_token(&mut write, &book.url, listing.token.as_deref()).await?;
        write.commit().await?;
    }
    let (mut written, mut unwritten) =
        group::write_back(dav, store, &collection, &book.url).await?;
    let (people, unsent) = person::write_back(dav, store, &collection, &book.url).await?;
    written += people;
    unwritten.extend(unsent);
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

/// The card at `at` as the server has it now.
pub(super) struct ServerCopy {
    pub(super) etag: String,
    pub(super) text: String,
}

/// The card at `at` in the collection, as the server has it now, or `None` where the server says
/// it is not there.
pub(super) async fn server_copy(
    dav: &Dav,
    collection: &Url,
    at: &Url,
) -> Result<Option<ServerCopy>, RuntimeError> {
    Ok(multiget(dav, collection, std::slice::from_ref(at))
        .await?
        .into_iter()
        .find_map(|(_, etag, text)| text.map(|text| ServerCopy { etag, text })))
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

/// Forget the cards at `hrefs`, whatever they were, and let go of the addresses they listed. How
/// many were there.
async fn drop_cards(
    write: &mut Write,
    url: &str,
    source: &str,
    hrefs: &[String],
) -> Result<usize, RuntimeError> {
    let mut gone = 0;
    let mut lost: Vec<String> = Vec::new();
    for href in hrefs {
        let id = CardId(href.clone());
        let listed = contact::card(write, &id).await?.map(|card| card.addresses);
        let group = contact::remove_group(write, &GroupId(href.clone())).await?;
        let person = contact::remove_card(write, &id).await?;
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
    cards: Vec<(Url, String, Option<String>)>,
) -> Result<(usize, usize), RuntimeError> {
    let mut kept = 0;
    let mut lost: Vec<String> = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    for (href, etag, data) in cards {
        match data {
            Some(data) => {
                lost.extend(put_card(write, url, source, href.as_str(), &etag, &data).await?);
                kept += 1;
            }
            // Gone between the listing and the fetch.
            None => gone.push(href.as_str().to_owned()),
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
    etag: &str,
    data: &str,
) -> Result<Vec<String>, RuntimeError> {
    let card = mail_domain::pim::vcard::parse(data).into_iter().next();
    let name = card.as_ref().and_then(|c| c.display_name());
    put_group(write, url, href, etag, card.as_ref(), name.as_deref(), data).await?;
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
