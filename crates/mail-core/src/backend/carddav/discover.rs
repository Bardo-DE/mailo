//! Finding a user's address books from whatever URL they were given (RFC 6352 §7, RFC 6764).
//!
//! People are handed one of three things: an address book's own URL, their principal's, or just
//! the server's. So the URL is asked what it is first, and an address book is the answer itself.
//! From anything else, and then from `/.well-known/carddav`, `dav_proto`'s [`Discovery`] says
//! what to ask next: the principal, its home sets, and the address books in them.

use super::{CardDavFailure, Dav, join, parse};
use crate::backend::{Error, FoundBook};
use dav_proto::carddav::AddressBookProperties;
use dav_proto::discovery::{self, Collection, Discovery, Origin, Step, Uri};
use dav_proto::{HomeSetKind, PropertyName, Propfind};
use url::Url;

impl Dav {
    /// Every address book reachable from `start`.
    pub(super) async fn discover(&self, start: &Url) -> Result<Vec<FoundBook>, Error> {
        let mut candidates = vec![join(start, "/.well-known/carddav")?];
        if !matches!(start.path(), "" | "/") {
            if let Some(book) = self.itself(start).await? {
                return Ok(vec![book]);
            }
            candidates.insert(0, start.clone());
        }
        let mut refused = None;
        for candidate in candidates {
            match self.walk(&candidate).await {
                Ok(books) if !books.is_empty() => return Ok(books),
                Ok(_) => {}
                // A URL that is not a DAV resource is a reason to try the next, not to stop: the
                // server's root answering 404 or 405 is what sends a client to `.well-known`.
                Err(e @ Error::CardDav(CardDavFailure::Refused { .. })) => refused = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(refused.unwrap_or_else(|| CardDavFailure::NotFound(start.to_string()).into()))
    }

    /// The address book at `url`, if that is what is there.
    async fn itself(&self, url: &Url) -> Result<Option<FoundBook>, Error> {
        let asked = Propfind::new(url.as_str())
            .properties([PropertyName::RESOURCETYPE, PropertyName::DISPLAYNAME])
            .build();
        let (url, reply) = match self.multistatus(asked, url, "PROPFIND").await {
            Ok(answered) => answered,
            Err(Error::CardDav(CardDavFailure::Refused { .. })) => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(reply
            .responses()
            .first()
            .map(AddressBookProperties::from)
            .filter(AddressBookProperties::is_address_book)
            .map(|props| FoundBook {
                url: url.into(),
                name: props.display_name,
            }))
    }

    /// The address books `endpoint` leads to: none where it is no DAV resource, or names none.
    async fn walk(&self, endpoint: &Url) -> Result<Vec<FoundBook>, Error> {
        let mut discovery = Discovery::new(uri(endpoint)?)
            .home_set(HomeSetKind::AddressBook)
            // iCloud keeps a person's books on another host. The credentials do not follow:
            // `Dav` sends them to the origin they were given for alone.
            .origin(Origin::Any);
        let mut answered = false;
        loop {
            match discovery.poll() {
                Step::Send(request) => {
                    let reply = self.once(&request, &parse(request.uri())?).await?;
                    let read = match &reply.location {
                        Some(to) => discovery.handle_redirect(to.as_str()),
                        None => discovery
                            .handle_response(reply.status.as_u16(), reply.body.as_bytes())
                            .inspect(|()| answered = true),
                    };
                    match read {
                        Ok(()) => {}
                        Err(e) => match failure(e, endpoint) {
                            CardDavFailure::Refused { .. } | CardDavFailure::Malformed(_)
                                if !answered =>
                            {
                                return Ok(Vec::new());
                            }
                            e => return Err(e.into()),
                        },
                    }
                }
                Step::Redirect(to) => discovery.follow(to).map_err(|e| failure(e, endpoint))?,
                Step::Done(found) => {
                    return Ok(found.collections.into_iter().map(book).collect());
                }
                step => {
                    return Err(CardDavFailure::Malformed(format!(
                        "looking for address books: {step:?}"
                    ))
                    .into());
                }
            }
        }
    }
}

fn uri(url: &Url) -> Result<Uri, CardDavFailure> {
    url.as_str()
        .parse()
        .map_err(|e| CardDavFailure::Malformed(format!("{url}: {e}")))
}

/// `collection` under the URL the server wrote. Discovery ends every one with a slash, and a
/// book is known by its URL: one the server writes without would be a second book.
fn book(collection: Collection) -> FoundBook {
    let url = collection.url.to_string();
    FoundBook {
        url: match collection.href.trim().ends_with('/') {
            true => url,
            false => url.trim_end_matches('/').to_owned(),
        },
        name: collection.display_name,
    }
}

fn failure(error: discovery::Error, endpoint: &Url) -> CardDavFailure {
    let refused = |status| CardDavFailure::Refused {
        status,
        what: "the search for address books",
    };
    match error {
        discovery::Error::Unauthorized => CardDavFailure::Unauthorized,
        discovery::Error::Forbidden => refused(403),
        discovery::Error::Status(status) => refused(status),
        discovery::Error::TooManyRedirects => CardDavFailure::Redirects(endpoint.to_string()),
        other => CardDavFailure::Malformed(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A book already synced is stored under the URL its server wrote, slash or none.
    #[test]
    fn a_book_keeps_the_url_the_server_wrote() {
        for path in ["/home/ada/contacts/", "/home/ada/contacts"] {
            let listing = format!(
                "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:carddav\">\
                 <d:response><d:href>{path}</d:href><d:propstat><d:prop><d:resourcetype>\
                 <d:collection/><c:addressbook/></d:resourcetype></d:prop>\
                 <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"
            );
            let home = "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:carddav\">\
                 <d:response><d:href>/</d:href><d:propstat><d:prop><c:addressbook-home-set>\
                 <d:href>/home/ada/</d:href></c:addressbook-home-set></d:prop>\
                 <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>";
            let start: Uri = "https://dav.example.test/".parse().unwrap();
            let mut discovery = Discovery::new(start).home_set(HomeSetKind::AddressBook);
            discovery.handle_response(207, home.as_bytes()).unwrap();
            discovery.handle_response(207, listing.as_bytes()).unwrap();
            let Step::Done(mut found) = discovery.poll() else {
                panic!("not done");
            };
            let found = book(found.collections.remove(0));
            assert_eq!(found.url, format!("https://dav.example.test{path}"));
        }
    }
}
