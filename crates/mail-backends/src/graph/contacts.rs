//! A mailbox's contacts as address books ([`Books`]): each contact folder is a book, read with
//! Graph's delta query, and each contact handed on as a vCard. Read only.
//!
//! A card is known by the contact's own URL, and a sync token is the delta link a listing ended
//! with. A listing that does not reach its delta link is an error, never a shorter listing, so
//! nothing is taken for deleted on the strength of part of one.
//!
//! A delta after the first may describe a changed contact only in part, so a changed card is
//! asked for again whole; a listing from nothing describes each one whole and is used as it is.

use super::client::{Client, json, segment};
use super::{Asked, GraphError};
use crate::{Answer, BookChanges, Books, CardCopy, CardDelete, CardPut, Error, FoundBook, How};
use mail_domain::pim::Postal;
use mail_domain::pim::vcard::{self, Details};
use mail_net::NetError;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Contacts per delta page, asked for with `Prefer: odata.maxpagesize`.
const PAGE: usize = 100;

/// Most contact folders followed.
const MAX_FOLDERS: usize = 200;

/// Most pages of one listing: past this the links are going round.
const MAX_PAGES: usize = 10_000;

/// What the default contacts folder is called here: Graph lists it under no name.
const DEFAULT_FOLDER: &str = "Contacts";

/// One signed-in user's contact folders.
#[derive(Debug)]
pub struct GraphContacts {
    client: Client,
    /// The cards a listing from nothing described whole, for [`Books::cards`].
    listed: Mutex<BTreeMap<String, CardCopy>>,
}

impl GraphContacts {
    /// Over `client`, whose tokens must be good for `Contacts.Read`.
    pub fn new(client: Client) -> Self {
        Self {
            client,
            listed: Mutex::default(),
        }
    }

    fn listed(&self) -> MutexGuard<'_, BTreeMap<String, CardCopy>> {
        // Entries are inserted whole: a poisoned lock still holds a coherent map.
        self.listed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn get(&self, url: &str) -> Result<Value, Error> {
        let response = self
            .client
            .send(Asked::Contacts, |http| {
                http.get(url)
                    .header("Prefer", format!("odata.maxpagesize={PAGE}"))
            })
            .await?;
        json(response, "contacts").await
    }

    /// Every item of the collection at `url`, over all its pages.
    async fn all(&self, url: String) -> Result<Vec<Value>, Error> {
        let mut items = Vec::new();
        let mut next = Some(url);
        for _ in 0..MAX_PAGES {
            let Some(url) = next.take() else {
                return Ok(items);
            };
            let mut page = self.get(&url).await?;
            next = page
                .get("@odata.nextLink")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if let Some(Value::Array(found)) = page.get_mut("value").map(Value::take) {
                items.extend(found);
            }
        }
        Err(unfinished())
    }

    /// The default folder, where it holds a contact to name it by, and every folder under it.
    async fn folders(&self) -> Result<Vec<FoundBook>, Error> {
        let first = self
            .get(&self.client.url("contacts?$top=1&$select=parentFolderId"))
            .await?;
        let mut found: Vec<(String, Option<String>)> = first
            .get("value")
            .and_then(|value| value.get(0))
            .and_then(|contact| text(contact, "parentFolderId"))
            .map(|id| (id.to_owned(), Some(DEFAULT_FOLDER.to_owned())))
            .into_iter()
            .collect();
        let mut seen: BTreeSet<String> = found.iter().map(|(id, _)| id.clone()).collect();
        let mut ask = vec![self.client.url("contactFolders?$top=100")];
        while let Some(url) = ask.pop() {
            for folder in self.all(url).await? {
                let Some(id) = text(&folder, "id") else {
                    continue;
                };
                if seen.len() < MAX_FOLDERS && seen.insert(id.to_owned()) {
                    found.push((
                        id.to_owned(),
                        text(&folder, "displayName").map(str::to_owned),
                    ));
                    ask.push(self.client.url(&format!(
                        "contactFolders/{}/childFolders?$top=100",
                        segment(id)
                    )));
                }
            }
        }
        Ok(found
            .into_iter()
            .map(|(id, name)| FoundBook {
                url: self.client.url(&format!("contactFolders/{}", segment(&id))),
                name,
            })
            .collect())
    }

    /// One whole round of `book`'s delta, from `since`. `None` where Graph no longer honours it.
    async fn round(&self, book: &str, since: Option<&str>) -> Result<Option<BookChanges>, Error> {
        let mut url = since.map_or_else(|| format!("{book}/contacts/delta"), str::to_owned);
        // By URL: a later page's word on a contact replaces an earlier one's.
        let mut members: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut removed: BTreeSet<String> = BTreeSet::new();
        for _ in 0..MAX_PAGES {
            let page = match self.get(&url).await {
                Ok(page) => page,
                // The link has expired: the folder is listed again from nothing.
                Err(Error::Graph(GraphError::Refused(refused)))
                    if refused.status == 410 && since.is_some() =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
            for item in super::pull::values(&page) {
                let Some(id) = text(item, "id") else {
                    continue;
                };
                let at = self.client.url(&format!("contacts/{}", segment(id)));
                if item.get("@removed").is_some() {
                    members.remove(&at);
                    removed.insert(at);
                    continue;
                }
                removed.remove(&at);
                let etag = text(item, "@odata.etag").map(str::to_owned);
                if since.is_none() {
                    self.listed().insert(
                        at.clone(),
                        CardCopy {
                            url: at.clone(),
                            etag: etag.clone(),
                            text: Some(card(id, item)),
                        },
                    );
                }
                members.insert(at, etag);
            }
            if let Some(next) = text(&page, "@odata.nextLink") {
                url = next.to_owned();
                continue;
            }
            let Some(end) = text(&page, "@odata.deltaLink") else {
                // Neither a way on nor an end: what has come so far is part of a listing.
                return Err(unfinished());
            };
            return Ok(Some(BookChanges {
                members: members.into_iter().collect(),
                removed: removed.into_iter().collect(),
                // Graph names no member it cannot report on.
                unreadable: Vec::new(),
                complete: since.is_none(),
                token: Some(end.to_owned()),
                how: match since {
                    Some(_) => How::Incremental,
                    None => How::Full,
                },
            }));
        }
        Err(unfinished())
    }

    /// The contact at `url` as it is now, with no text where it is gone.
    async fn one(&self, url: &str) -> Result<CardCopy, Error> {
        let item = match self.get(url).await {
            Ok(item) => item,
            Err(Error::Graph(GraphError::Refused(refused))) if refused.status == 404 => {
                return Ok(CardCopy {
                    url: url.to_owned(),
                    etag: None,
                    text: None,
                });
            }
            Err(error) => return Err(error),
        };
        // An answer that names no contact is not one to keep.
        let id = text(&item, "id").ok_or_else(unfinished)?;
        Ok(CardCopy {
            url: url.to_owned(),
            etag: text(&item, "@odata.etag").map(str::to_owned),
            text: Some(card(id, &item)),
        })
    }
}

impl Books for GraphContacts {
    fn find<'a>(&'a self, _: &'a str) -> Answer<'a, Result<Vec<FoundBook>, Error>> {
        Box::pin(self.folders())
    }

    fn changes<'a>(
        &'a self,
        book: &'a str,
        since: Option<&'a str>,
    ) -> Answer<'a, Result<BookChanges, Error>> {
        Box::pin(async move {
            if let Some(since) = since
                && let Some(changes) = self.round(book, Some(since)).await?
            {
                return Ok(changes);
            }
            self.round(book, None).await?.ok_or_else(unfinished)
        })
    }

    // Nothing is written to it, so no card is ever asked of it in a version.
    fn takes_v4<'a>(&'a self, _: &'a str) -> Answer<'a, Result<bool, Error>> {
        Box::pin(async { Ok(false) })
    }

    fn cards<'a>(
        &'a self,
        _: &'a str,
        wanted: &'a [String],
    ) -> Answer<'a, Result<Vec<CardCopy>, Error>> {
        Box::pin(async move {
            let mut cards = Vec::with_capacity(wanted.len());
            for url in wanted {
                let held = self.listed().get(url).cloned();
                cards.push(match held {
                    Some(card) => card,
                    None => self.one(url).await?,
                });
            }
            Ok(cards)
        })
    }

    fn put<'a>(
        &'a self,
        _: &'a str,
        _: Option<&'a str>,
        _: String,
    ) -> Answer<'a, Result<CardPut, Error>> {
        // Read only: `405 Method Not Allowed`, without asking.
        Box::pin(async { Ok(CardPut::Refused(405)) })
    }

    fn create<'a>(&'a self, _: &'a str, _: String) -> Answer<'a, Result<CardPut, Error>> {
        // Read only, as above.
        Box::pin(async { Ok(CardPut::Refused(405)) })
    }

    fn delete<'a>(
        &'a self,
        _: &'a str,
        _: Option<&'a str>,
    ) -> Answer<'a, Result<CardDelete, Error>> {
        Box::pin(async { Ok(CardDelete::Refused(405)) })
    }
}

/// A listing that stopped before its end.
fn unfinished() -> Error {
    Error::Net(NetError::connect(
        super::client::GRAPH,
        "the list of contacts stopped before its end".to_owned(),
    ))
}

fn text<'a>(item: &'a Value, name: &str) -> Option<&'a str> {
    item.get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// The contact `item`, whose id is `id`, as a vCard.
fn card(id: &str, item: &Value) -> String {
    let list = |name: &str| {
        item.get(name)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    let emails = list("emailAddresses")
        .filter_map(|one| text(one, "address"))
        .map(str::to_owned)
        .collect();
    let phones = text(item, "mobilePhone")
        .into_iter()
        .chain(list("businessPhones").filter_map(Value::as_str))
        .chain(list("homePhones").filter_map(Value::as_str))
        .map(str::to_owned)
        .collect();
    let postal = [("homeAddress", "home"), ("businessAddress", "work")]
        .into_iter()
        .filter_map(|(name, kind)| {
            let address = item.get(name)?;
            // A part Graph leaves out is an empty part.
            let part = |name| text(address, name).unwrap_or_default().to_owned();
            Some(Postal {
                kinds: vec![kind.to_owned()],
                street: part("street"),
                locality: part("city"),
                region: part("state"),
                code: part("postalCode"),
                country: part("countryOrRegion"),
                ..Postal::default()
            })
        })
        .filter(|postal| !postal.is_empty())
        .collect();
    let name = text(item, "displayName")
        .map(str::to_owned)
        .unwrap_or_else(|| {
            [text(item, "givenName"), text(item, "surname")]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ")
        });
    let details = Details {
        name,
        emails,
        phones,
        postal,
        // A contact with no company or note shows an empty field.
        org: text(item, "companyName").unwrap_or_default().to_owned(),
        note: text(item, "personalNotes").unwrap_or_default().to_owned(), // no note is an empty one
        photo: None,
    };
    let empty = vcard::Card {
        uid: Some(id.to_owned()),
        ..vcard::Card::new()
    };
    vcard::write(&vcard::apply(empty, &details))
}
