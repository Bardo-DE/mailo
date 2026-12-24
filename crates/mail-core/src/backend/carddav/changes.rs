//! What changed in an address book, and its cards.
//!
//! Three ways to learn what changed, best first:
//!
//! 1. `sync-collection` from the stored token (RFC 6578): only what changed, and a 404 for what
//!    went. A server that no longer honours the token (`403`/`409` with `valid-sync-token`, or
//!    any refusal) is asked again from scratch.
//! 2. `sync-collection` with an empty token: every member and a first token.
//! 3. For a server without RFC 6578, a `PROPFIND` of every member's etag.

use super::{CardDavFailure, Dav, join, parse, same};
use crate::backend::{BookChanges, CardCopy, Error, How};
use dav_proto::carddav::AddressBookProperties;
use dav_proto::{
    Depth, Multiget, PropertyName, Propfind, ResourceType, SyncChange, SyncCollection, SyncEnd,
    SyncLevel, SyncReport,
};
use url::Url;

impl Dav {
    /// What changed in `collection` since `token`, asked the best way the server has.
    pub(super) async fn listing(
        &self,
        collection: &Url,
        token: Option<&str>,
    ) -> Result<BookChanges, Error> {
        // From the token, then from nothing where it is no longer good, then without sync at all.
        for from in token.map(Some).into_iter().chain([None]) {
            match report_changes(self, collection, from).await {
                Err(Error::CardDav(CardDavFailure::Refused { .. })) => {}
                answer => return answer,
            }
        }
        etags(self, collection).await
    }

    /// The cards at `wanted`, by `addressbook-multiget`.
    pub(super) async fn multiget(
        &self,
        collection: &Url,
        wanted: &[String],
    ) -> Result<Vec<CardCopy>, Error> {
        let wanted: Vec<Url> = wanted
            .iter()
            .map(|at| parse(at))
            .collect::<Result<_, _>>()?;
        let asked = Multiget::address_book(collection.as_str())
            .hrefs(wanted.iter().map(Url::path))
            .build();
        let (url, reply) = self
            .multistatus(asked, collection, "addressbook-multiget")
            .await?;
        let mut cards = Vec::new();
        for response in reply.responses() {
            let props = AddressBookProperties::from(response);
            // Neither gone nor given: the server said nothing of it to act on.
            if !response.is_not_found() && props.address_data.is_none() {
                continue;
            }
            cards.push(CardCopy {
                url: join(&url, response.href())?.into(),
                etag: props.etag.map(String::from),
                text: props.address_data.filter(|_| !response.is_not_found()),
            });
        }
        Ok(cards)
    }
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
) -> Result<BookChanges, Error> {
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
            let href = join(&url, &href)?;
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
            SyncEnd::Truncated(_) => return Err(truncated().into()),
            SyncEnd::NoToken if reply.iter().any(|r| r.status() == Some(507)) => {
                return Err(truncated().into());
            }
            _ => break None,
        }
    };
    Ok(BookChanges {
        members: members
            .into_iter()
            .map(|(at, etag)| (at.into(), etag))
            .collect(),
        removed: removed.into_iter().map(String::from).collect(),
        unreadable: unreadable.into_iter().map(String::from).collect(),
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
async fn etags(dav: &Dav, collection: &Url) -> Result<BookChanges, Error> {
    let asked = Propfind::new(collection.as_str())
        .depth(Depth::One)
        .properties([PropertyName::GETETAG, PropertyName::RESOURCETYPE])
        .build();
    let (url, reply) = dav
        .multistatus(asked, collection, "the etag PROPFIND")
        .await?;
    let mut members = Vec::new();
    for response in reply.responses() {
        let href = join(&url, response.href())?;
        let props = AddressBookProperties::from(response);
        if same(&href, collection) || props.resource_types.contains(&ResourceType::Collection) {
            continue;
        }
        members.push((href.into(), props.etag.map(String::from)));
    }
    Ok(BookChanges {
        members,
        removed: Vec::new(),
        unreadable: Vec::new(),
        complete: true,
        token: None,
        how: How::Etags,
    })
}
