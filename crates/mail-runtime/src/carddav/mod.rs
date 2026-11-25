//! CardDAV (RFC 6352): finding a user's address books and reading them into the contacts table.
//!
//! The requests are built and the replies read by `account_dav_proto`; this module sends them.
//! Cards come down and become contacts under [`mail_store::Origin::Book`]; a `KIND:group` card
//! becomes a [`mail_store::Group`] and any other a [`mail_store::PersonCard`]. What is written
//! back is a group or a person's card edited here ([`mail_store::Edit::Edited`]): the next sync
//! of its book sends it with `PUT`, conditional on the etag last seen (RFC 6352 §6.3.2, RFC 9110
//! §13.1.1).
//!
//! HTTPS only, whatever URL is given: every request carries a password or a bearer token.
//! Redirects are followed by hand rather than by the client, because the one CardDAV depends on
//! — `/.well-known/carddav` (RFC 6764) — is usually a `301` answered to a `PROPFIND`, which the
//! client would turn into a `GET`; and because credentials go only to the origin they were given
//! for, never to wherever a redirect points.

mod discover;
mod group;
mod person;
mod sync;

pub use discover::{Collection, discover};
pub use group::{Unwritten, group_card};
pub use sync::{How, Synced, sync};

use crate::RuntimeError;
use mail_domain::{Retry, Retryable};
use mail_net::Failure;
use reqwest::{Method, StatusCode};
use std::fmt;
use std::time::Duration;
use url::Url;

/// How long one request may take. Address books are small, but a first multiget of a large one
/// is a few megabytes over a phone connection.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// The most redirects one request follows.
const REDIRECTS: usize = 5;

/// How a CardDAV server is signed in to.
#[derive(Clone, PartialEq, Eq)]
pub enum DavAuth {
    /// HTTP Basic (RFC 7617), for a server with its own password.
    Basic { user: String, password: String },
    /// An OAuth bearer token (RFC 6750): the account's own sign-in, for a provider whose
    /// address book accepts it.
    Bearer(String),
}

// By hand, like `Credential`'s: a derived Debug puts the secret in every log line.
impl fmt::Debug for DavAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DavAuth::Basic { user, .. } => f
                .debug_struct("DavAuth::Basic")
                .field("user", user)
                .field("password", &"<redacted>")
                .finish(),
            DavAuth::Bearer(_) => f.write_str("DavAuth::Bearer(<redacted>)"),
        }
    }
}

impl DavAuth {
    /// The `Authorization` value to send.
    fn header(&self) -> String {
        use base64::Engine as _;
        match self {
            DavAuth::Basic { user, password } => format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
            ),
            DavAuth::Bearer(token) => format!("Bearer {token}"),
        }
    }
}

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
    /// No answer: the name did not resolve, the connection failed, TLS failed, or it timed out.
    #[error("could not reach the address book server: {0}")]
    Unreachable(String),
}

impl Retryable for CardDavFailure {
    fn retry(&self) -> Retry {
        match self {
            CardDavFailure::Unauthorized => Retry::NeedsReauth,
            CardDavFailure::Refused {
                status: 429 | 500..=599,
                ..
            } => Retry::After(Duration::from_secs(60)),
            CardDavFailure::Unreachable(_) => Retry::After(Duration::from_secs(5)),
            other => Retry::Fatal(other.to_string()),
        }
    }
}

impl From<CardDavFailure> for RuntimeError {
    fn from(failure: CardDavFailure) -> Self {
        RuntimeError::CardDav(failure)
    }
}

/// A client for CardDAV: https only, [`TIMEOUT`], redirects left to [`Dav`].
///
/// A builder so a test can add a root it trusts and point a name at a local listener.
pub fn client_builder() -> reqwest::ClientBuilder {
    mail_net::roots::trusting_system(reqwest::Client::builder())
        .timeout(TIMEOUT)
        .connect_timeout(Duration::from_secs(15))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
}

/// [`client_builder`], built.
pub fn client() -> Result<reqwest::Client, RuntimeError> {
    client_builder()
        .build()
        .map_err(|e| RuntimeError::Connect(Failure::new("cannot build an HTTP client", e)))
}

/// One server, signed in to.
#[derive(Debug, Clone)]
pub struct Dav {
    http: reqwest::Client,
    auth: DavAuth,
    /// The origin the credentials were given for. Nothing else is sent them.
    origin: url::Origin,
}

/// What came back from one request, before redirects and statuses are read.
#[derive(Debug)]
struct Raw {
    status: StatusCode,
    location: Option<String>,
    etag: Option<String>,
    body: String,
}

/// A reply: where it finally came from, its status, its `ETag` and its body.
#[derive(Debug)]
struct Reply {
    url: Url,
    status: StatusCode,
    etag: Option<String>,
    body: String,
}

/// What one request sends beyond its method and URL.
struct Request<'a> {
    depth: Option<&'a str>,
    content_type: &'static str,
    /// `If-Match`: the etag the resource must still have.
    if_match: Option<&'a str>,
    body: String,
}

/// How a `PUT` of a card went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Put {
    /// Stored. The new etag when the server said it; RFC 6352 §6.3.2.3 lets a server that
    /// changed what it stored leave it out.
    Stored(Option<String>),
    /// `412`: the card changed on the server since its etag was read.
    Changed,
}

impl Dav {
    /// A session with the server at `base`, which must be https.
    pub fn new(http: reqwest::Client, base: &Url, auth: DavAuth) -> Result<Self, RuntimeError> {
        https(base)?;
        Ok(Self {
            http,
            auth,
            origin: base.origin(),
        })
    }

    /// An href from a reply, as a URL: relative ones against the URL that was asked.
    fn resolve(&self, base: &Url, href: &str) -> Result<Url, CardDavFailure> {
        let url = base
            .join(href)
            .map_err(|e| CardDavFailure::Malformed(format!("{href}: {e}")))?;
        https(&url)?;
        Ok(url)
    }

    /// Send one request, following redirects with the same method and body.
    async fn send(
        &self,
        method: &str,
        url: &Url,
        request: Request<'_>,
    ) -> Result<Reply, CardDavFailure> {
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|e| CardDavFailure::Malformed(e.to_string()))?;
        let mut at = url.clone();
        for _ in 0..=REDIRECTS {
            https(&at)?;
            let mut headers: Vec<(&'static str, String)> =
                vec![("Content-Type", request.content_type.to_owned())];
            if let Some(depth) = request.depth {
                headers.push(("Depth", depth.to_owned()));
            }
            if let Some(etag) = request.if_match {
                headers.push(("If-Match", etag.to_owned()));
            }
            if at.origin() == self.origin {
                headers.push(("Authorization", self.auth.header()));
            }
            let raw = exchange(&self.http, &method, &at, &headers, &request.body).await?;
            if raw.status.is_redirection()
                && let Some(location) = &raw.location
            {
                at = at
                    .join(location)
                    .map_err(|e| CardDavFailure::Malformed(format!("{location}: {e}")))?;
                continue;
            }
            if raw.status == StatusCode::UNAUTHORIZED {
                return Err(CardDavFailure::Unauthorized);
            }
            return Ok(Reply {
                url: at,
                status: raw.status,
                etag: raw.etag,
                body: raw.body,
            });
        }
        Err(CardDavFailure::Redirects(url.to_string()))
    }

    /// A `PROPFIND` or `REPORT` whose answer must be `207 Multi-Status`.
    async fn multistatus(
        &self,
        method: &str,
        url: &Url,
        depth: &str,
        body: String,
        what: &'static str,
    ) -> Result<(Url, account_dav_proto::Multistatus), CardDavFailure> {
        let request = Request {
            depth: Some(depth),
            content_type: "application/xml; charset=utf-8",
            if_match: None,
            body,
        };
        let reply = self.send(method, url, request).await?;
        if reply.status != StatusCode::MULTI_STATUS {
            return Err(CardDavFailure::Refused {
                status: reply.status.as_u16(),
                what,
            });
        }
        let parsed = account_dav_proto::parse_multistatus(&reply.body)
            .map_err(|e| CardDavFailure::Malformed(e.to_string()))?;
        Ok((reply.url, parsed))
    }

    /// `PUT` the vCard `text` at `url` if the card there still has `etag` (RFC 6352 §6.3.2).
    /// An empty `etag` — a server that never gave one — sends it unconditionally.
    pub(crate) async fn put_card(
        &self,
        url: &Url,
        etag: &str,
        text: String,
    ) -> Result<Put, CardDavFailure> {
        let request = Request {
            depth: None,
            content_type: "text/vcard; charset=utf-8",
            if_match: (!etag.is_empty()).then_some(etag),
            body: text,
        };
        let reply = self.send("PUT", url, request).await?;
        match reply.status {
            status if status.is_success() => Ok(Put::Stored(reply.etag)),
            StatusCode::PRECONDITION_FAILED => Ok(Put::Changed),
            status => Err(CardDavFailure::Refused {
                status: status.as_u16(),
                what: "the PUT of a card",
            }),
        }
    }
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

/// One request through a client of ours.
async fn exchange(
    http: &reqwest::Client,
    method: &Method,
    url: &Url,
    headers: &[(&'static str, String)],
    body: &str,
) -> Result<Raw, CardDavFailure> {
    let mut sending = http
        .request(method.clone(), url.clone())
        .body(body.to_owned());
    for (name, value) in headers {
        sending = sending.header(*name, value.as_str());
    }
    let response = sending.send().await.map_err(|e| unreachable(&e))?;
    let status = response.status();
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let (location, etag) = (
        header(reqwest::header::LOCATION),
        header(reqwest::header::ETAG),
    );
    let body = mail_net::http::text_up_to(response, mail_net::http::MAX_DOCUMENT)
        .await
        .map_err(|e| unreachable(&e))?;
    Ok(Raw {
        status,
        location,
        etag,
        body,
    })
}

/// A failure of the transport, with the causes under it.
fn unreachable(err: &(dyn std::error::Error + 'static)) -> CardDavFailure {
    let mut out = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        out.push_str(": ");
        out.push_str(&cause.to_string());
        source = cause.source();
    }
    CardDavFailure::Unreachable(out)
}
