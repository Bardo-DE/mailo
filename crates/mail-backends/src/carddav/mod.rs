//! CardDAV (RFC 6352): finding a user's address books, reading them and writing cards back.
//!
//! The requests are built and the replies read by `dav_proto`; this module sends them.
//!
//! HTTPS only, whatever URL is given: every request carries a password or a bearer token.
//! Redirects are followed by hand rather than by the client, because the one CardDAV depends on
//! — `/.well-known/carddav` (RFC 6764) — is usually a `301` answered to a `PROPFIND`, which the
//! client would turn into a `GET`; and because credentials go only to the origin they were given
//! for, never to wherever a redirect points.

mod changes;
mod discover;

use super::{Answer, BookChanges, Books, CardCopy, CardDelete, CardPut, Error, FoundBook, Login};
use dav_proto::{ETag, Multistatus, PropertyName, Propfind, WriteResponse, WriteStatus, ns};
use mail_domain::{Retry, Retryable};
use mail_net::NetError;
use mail_net::clients::Redirects;
use mail_net::refusal::classify;
use reqwest::{Method, StatusCode, header};
use std::time::Duration;
use url::Url;

/// Who the server is, in an error.
const SERVER: &str = "the address book server";

/// How long one request may take. Address books are small, but a first multiget of a large one
/// is a few megabytes over a phone connection.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// The most redirects one request follows.
const REDIRECTS: usize = 5;

/// Why a CardDAV exchange did not work.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CardDavFailure {
    /// `401`: the password or token was refused.
    #[error("the address book server refused the sign-in")]
    Unauthorized,
    /// Any other status the exchange could not go on from.
    #[error("the address book server answered {status} to {what}")]
    Refused { status: u16, what: &'static str },
    /// Discovery found no address book.
    #[error("no address book was found at {0}")]
    NotFound(String),
    /// A redirect or an href pointed somewhere other than `https:`.
    #[error("{0} is not an https address; nothing was sent there")]
    Insecure(String),
    /// A redirect loop, or a chain longer than [`REDIRECTS`].
    #[error("too many redirects from {0}")]
    Redirects(String),
    /// The reply was not the document asked for.
    #[error("{0}")]
    Malformed(String),
}

impl Retryable for CardDavFailure {
    fn retry(&self) -> Retry {
        match self {
            CardDavFailure::Unauthorized => Retry::NeedsReauth,
            CardDavFailure::Refused { status, .. } => classify(*status, None).retry(),
            _ => Retry::Fatal,
        }
    }
}

/// A client for CardDAV: https only, [`TIMEOUT`], redirects left to [`Dav`].
///
/// A builder so a test can add a root it trusts and point a name at a local listener.
pub fn client_builder() -> reqwest::ClientBuilder {
    mail_net::clients::account_builder(Redirects::None)
        .timeout(TIMEOUT)
        .connect_timeout(Duration::from_secs(15))
        .https_only(true)
}

/// [`client_builder`], built.
pub fn client() -> Result<reqwest::Client, Error> {
    Ok(mail_net::clients::build(client_builder())?)
}

/// One server, signed in to.
#[derive(Debug)]
pub struct Dav {
    http: reqwest::Client,
    login: Login,
    /// The origin the credentials were given for. Nothing else is sent them.
    origin: url::Origin,
}

/// A reply: where it came from, its status, where it points to, its `ETag` and its body.
#[derive(Debug)]
struct Reply {
    url: Url,
    status: StatusCode,
    location: Option<Url>,
    etag: Option<String>,
    body: String,
}

impl Dav {
    /// A session with the server at `base`, which must be https.
    pub fn new(http: reqwest::Client, base: &Url, login: Login) -> Result<Self, Error> {
        https(base)?;
        Ok(Self {
            http,
            login,
            origin: base.origin(),
        })
    }

    /// Send one request to `url`, following redirects with the same method and body.
    async fn send(&self, request: &dav_proto::Request, url: &Url) -> Result<Reply, Error> {
        let mut at = url.clone();
        for _ in 0..=REDIRECTS {
            let reply = self.once(request, &at).await?;
            match reply.location {
                Some(to) => at = to,
                None => return Ok(reply),
            }
        }
        Err(CardDavFailure::Redirects(url.to_string()).into())
    }

    /// Send one request to `at` and no further. The headers are the ones `request` carries; the
    /// credentials are added for the origin they were given for.
    async fn once(&self, request: &dav_proto::Request, at: &Url) -> Result<Reply, Error> {
        https(at)?;
        let method = Method::from_bytes(request.method().as_bytes())
            .map_err(|e| CardDavFailure::Malformed(e.to_string()))?;
        let build = || {
            request.headers().fold(
                self.http
                    .request(method.clone(), at.clone())
                    .body(request.body().to_owned()),
                |sending, (name, value)| sending.header(name, value),
            )
        };
        let unreachable = |e: mail_net::Source| Error::Net(NetError::connect(SERVER, e));
        let response = if at.origin() == self.origin {
            self.login.send(SERVER, build).await?
        } else {
            build().send().await.map_err(|e| unreachable(e.into()))?
        };
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(CardDavFailure::Unauthorized.into());
        }
        let said = |name| {
            response
                .headers()
                .get(name)
                // a header that is not text is not there
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let location = said(header::LOCATION)
            .filter(|_| status.is_redirection())
            .map(|to| join(at, &to))
            .transpose()?;
        let etag = said(header::ETAG);
        let body = mail_net::http::text_up_to(response, mail_net::http::MAX_DOCUMENT)
            .await
            .map_err(|e| unreachable(e.into()))?;
        Ok(Reply {
            url: at.clone(),
            status,
            location,
            etag,
            body,
        })
    }

    /// A `PROPFIND` or `REPORT` whose answer must be `207 Multi-Status`.
    async fn multistatus(
        &self,
        request: dav_proto::Request,
        url: &Url,
        what: &'static str,
    ) -> Result<(Url, Multistatus), Error> {
        let reply = self.send(&request, url).await?;
        if reply.status != StatusCode::MULTI_STATUS {
            return Err(CardDavFailure::Refused {
                status: reply.status.as_u16(),
                what,
            }
            .into());
        }
        let parsed = Multistatus::from_bytes(reply.body.as_bytes())
            .map_err(|e| CardDavFailure::Malformed(e.to_string()))?;
        Ok((reply.url, parsed))
    }

    /// Whether the book at `url` lists vCard 4.0 among what it takes. A server that refuses the
    /// question does not.
    async fn supports_v4(&self, url: &Url) -> Result<bool, Error> {
        let data = PropertyName::new(ns::CARDDAV, "supported-address-data");
        let request = Propfind::new(url.as_str()).property(data.clone()).build();
        let reply = match self
            .multistatus(request, url, "supported-address-data")
            .await
        {
            Ok((_, reply)) => reply,
            Err(Error::CardDav(CardDavFailure::Refused { .. })) => return Ok(false),
            Err(other) => return Err(other),
        };
        Ok(reply
            .responses()
            .iter()
            .filter_map(|response| response.property(&data))
            .flat_map(|property| &property.children)
            .any(|kind| kind.attribute("version") == Some("4.0")))
    }

    /// `PUT` the vCard `text` at `url` if the card there still has `etag` (RFC 6352 §6.3.2).
    async fn write(&self, url: &Url, etag: Option<&str>, text: String) -> Result<CardPut, Error> {
        let request = dav_proto::Put::card(url.as_str(), text)
            .if_match(etag.map(ETag::new))
            .build();
        self.put_card(request, url).await
    }

    /// `PUT` the vCard `text` at `url` if nothing is there (`If-None-Match: *`).
    async fn make(&self, url: &Url, text: String) -> Result<CardPut, Error> {
        let request = dav_proto::Put::card(url.as_str(), text)
            .create_only()
            .build();
        self.put_card(request, url).await
    }

    /// `DELETE` the card at `url` if it still has `etag`.
    async fn unmake(&self, url: &Url, etag: Option<&str>) -> Result<CardDelete, Error> {
        let request = dav_proto::Delete::new(url.as_str())
            .if_match(etag.map(ETag::new))
            .build();
        let reply = self.send(&request, url).await?;
        Ok(match reply.status {
            StatusCode::PRECONDITION_FAILED => CardDelete::Changed,
            // Already gone is what was asked.
            StatusCode::NOT_FOUND | StatusCode::GONE => CardDelete::Deleted,
            status if status.is_success() => CardDelete::Deleted,
            status => CardDelete::Refused(status.as_u16()),
        })
    }

    async fn put_card(&self, request: dav_proto::Request, url: &Url) -> Result<CardPut, Error> {
        let reply = self.send(&request, url).await?;
        let status = reply.status.as_u16();
        let etag = reply.etag.as_deref().map(|etag| ("ETag", etag));
        let written = WriteResponse::from_parts(status, etag);
        Ok(match written.status {
            WriteStatus::PreconditionFailed => CardPut::Changed,
            _ if reply.status.is_success() => CardPut::Stored(written.etag.map(String::from)),
            _ => CardPut::Refused(status),
        })
    }
}

impl Books for Dav {
    fn find<'a>(&'a self, start: &'a str) -> Answer<'a, Result<Vec<FoundBook>, Error>> {
        Box::pin(async move { self.discover(&parse(start)?).await })
    }

    fn changes<'a>(
        &'a self,
        book: &'a str,
        since: Option<&'a str>,
    ) -> Answer<'a, Result<BookChanges, Error>> {
        Box::pin(async move { self.listing(&parse(book)?, since).await })
    }

    fn takes_v4<'a>(&'a self, book: &'a str) -> Answer<'a, Result<bool, Error>> {
        Box::pin(async move { self.supports_v4(&parse(book)?).await })
    }

    fn cards<'a>(
        &'a self,
        book: &'a str,
        wanted: &'a [String],
    ) -> Answer<'a, Result<Vec<CardCopy>, Error>> {
        Box::pin(async move { self.multiget(&parse(book)?, wanted).await })
    }

    fn put<'a>(
        &'a self,
        url: &'a str,
        etag: Option<&'a str>,
        vcard: String,
    ) -> Answer<'a, Result<CardPut, Error>> {
        Box::pin(async move { self.write(&parse(url)?, etag, vcard).await })
    }

    fn create<'a>(&'a self, url: &'a str, vcard: String) -> Answer<'a, Result<CardPut, Error>> {
        Box::pin(async move { self.make(&parse(url)?, vcard).await })
    }

    fn delete<'a>(
        &'a self,
        url: &'a str,
        etag: Option<&'a str>,
    ) -> Answer<'a, Result<CardDelete, Error>> {
        Box::pin(async move { self.unmake(&parse(url)?, etag).await })
    }
}

fn parse(url: &str) -> Result<Url, CardDavFailure> {
    Url::parse(url).map_err(|e| CardDavFailure::Malformed(format!("{url}: {e}")))
}

/// An href from a reply, as a URL: relative ones against the URL that was asked.
fn join(base: &Url, href: &str) -> Result<Url, CardDavFailure> {
    let url = base
        .join(href)
        .map_err(|e| CardDavFailure::Malformed(format!("{href}: {e}")))?;
    https(&url)?;
    Ok(url)
}

fn https(url: &Url) -> Result<(), CardDavFailure> {
    if url.scheme() == "https" {
        Ok(())
    } else {
        Err(CardDavFailure::Insecure(url.to_string()))
    }
}

/// Whether two URLs name the same collection, a trailing slash either way.
fn same(a: &Url, b: &Url) -> bool {
    a.as_str().trim_end_matches('/') == b.as_str().trim_end_matches('/')
}
