//! The network half of looking things up: DNS and plain HTTPS fetches.
//!
//! Account discovery itself is `account-discover`'s (what each answer means, and the order the
//! sources are asked in); it asks through two seams, `account_discover::Dns` and
//! `http_core::Http`. This module implements the first over the system resolver (hickory,
//! [`SystemDns`]) and the second over [`crate::net::clients`] ([`Documents`]).
//!
//! [`SystemDns`] also answers BIMI's TXT lookups (`crate::runtime::bimi::Txt`), which is why it is a
//! type of its own and not part of a discovery module.
//!
//! HTTPS only, with certificate verification, and no plain-HTTP fallback: a configuration
//! document fetched in the clear could name any server at all. Redirects are followed to `https:`
//! only. A caller that wants a bound on a whole search wraps it in [`TOTAL`].

use crate::net::http::{BodyError, body_up_to};
use account_discover::{Dns, DnsError, MxRecord, SrvRecord};
use account_provider::DomainName;
use http_core::http::{Request, Response};
use http_core::{Http, HttpError};
use std::fmt;
use std::time::Duration;

/// How long a server may say nothing, and how long a DNS query may take.
pub const PER_REQUEST: Duration = Duration::from_secs(4);

/// How long a whole discovery search may take.
pub const TOTAL: Duration = Duration::from_secs(25);

/// The most a fetched document may weigh: a longer one is [`http_core::HttpError::TooLarge`]. Real
/// configuration documents are a few kilobytes.
pub const DOCUMENT_LIMIT: usize = 256 * 1024;

/// The most redirects to follow.
const REDIRECTS: usize = 3;

/// Why a DNS question was not answered with records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Miss {
    /// The source answered: there is nothing there (no records).
    Absent,
    /// No answer: the resolver or the network failed, or it timed out.
    Unreachable(String),
}

/// The system's resolver, from `/etc/resolv.conf` or the platform's equivalent.
pub struct SystemDns(hickory_resolver::TokioResolver);

impl fmt::Debug for SystemDns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SystemDns")
    }
}

impl SystemDns {
    pub fn new() -> Result<Self, crate::net::NetError> {
        let mut builder = hickory_resolver::TokioResolver::builder_tokio()
            .map_err(|e| crate::net::NetError::connect("no DNS configuration", e))?;
        builder.options_mut().timeout = PER_REQUEST;
        builder.options_mut().attempts = 1;
        builder
            .build()
            .map(SystemDns)
            .map_err(|e| crate::net::NetError::connect("cannot start a resolver", e))
    }

    /// The TXT records at `name`, each one's strings joined as RFC 7208 §3.3 joins SPF's. A
    /// string that is not UTF-8 is read lossily: every record read from TXT here is ASCII.
    pub async fn txt_records(&self, name: &str) -> Result<Vec<String>, Miss> {
        use hickory_resolver::proto::rr::RData;
        let lookup = self.0.txt_lookup(name).await.map_err(dns_miss)?;
        Ok(lookup
            .answers()
            .iter()
            .filter_map(|record| match &record.data {
                RData::TXT(txt) => Some(
                    txt.txt_data
                        .iter()
                        .map(|part| String::from_utf8_lossy(part))
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect())
    }
}

/// `account-discover`'s DNS seam over the system resolver.
impl Dns for SystemDns {
    async fn srv(&self, name: &str) -> Result<Vec<SrvRecord>, DnsError> {
        use hickory_resolver::proto::rr::RData;
        let lookup = self.0.srv_lookup(name).await.map_err(fault)?;
        Ok(lookup
            .answers()
            .iter()
            .filter_map(|record| match &record.data {
                // A target that is not a name (`.`, the service decidedly not offered) is no host.
                RData::SRV(srv) => Some(SrvRecord {
                    priority: srv.priority,
                    weight: srv.weight,
                    port: srv.port,
                    // a target that is no host name is left out
                    target: DomainName::parse(&srv.target.to_utf8()).ok()?,
                }),
                _ => None,
            })
            .collect())
    }

    async fn mx(&self, domain: &DomainName) -> Result<Vec<MxRecord>, DnsError> {
        use hickory_resolver::proto::rr::RData;
        let lookup = self.0.mx_lookup(domain.as_str()).await.map_err(fault)?;
        Ok(lookup
            .answers()
            .iter()
            .filter_map(|record| match &record.data {
                // The null MX (RFC 7505) names `.`, which is no host and is left out.
                RData::MX(mx) => Some(MxRecord {
                    preference: mx.preference,
                    // an exchange that is no host name is left out
                    host: DomainName::parse(&mx.exchange.to_utf8()).ok()?,
                }),
                _ => None,
            })
            .collect())
    }
}

fn dns_miss(e: hickory_resolver::net::NetError) -> Miss {
    if e.is_no_records_found() {
        Miss::Absent
    } else {
        Miss::Unreachable(e.to_string())
    }
}

fn fault(e: hickory_resolver::net::NetError) -> DnsError {
    if e.is_no_records_found() {
        DnsError::NoRecords
    } else {
        DnsError::resolver(e)
    }
}

/// A client configured for fetching configuration documents: https only, redirects only to
/// `https:` and at most [`REDIRECTS`] of them, and [`PER_REQUEST`] for each server on the way.
///
/// Not kept to the public internet as [`crate::net::public`]'s clients are: discovery starts from the
/// person's own address, and a self-hosted or split-horizon server on their network (a private
/// address, a `.home.arpa` name) is the one they are adding. That holds for a redirect too.
///
/// A builder so a test can trust its own certificate and point names at a local listener;
/// everything that makes the fetch safe is already set.
pub fn client_builder() -> reqwest::ClientBuilder {
    let every_hop = PER_REQUEST * (REDIRECTS as u32 + 1);
    crate::net::clients::account_builder(crate::net::clients::Redirects::HttpsUpTo(REDIRECTS))
        .timeout(every_hop)
        .read_timeout(PER_REQUEST)
        .connect_timeout(PER_REQUEST)
        .https_only(true)
}

/// `account-discover`'s HTTP seam over a client of [`client_builder`]'s, reading at most
/// [`DOCUMENT_LIMIT`] bytes of each answer.
#[derive(Debug, Clone)]
pub struct Documents(reqwest::Client);

impl Documents {
    pub fn new() -> Result<Self, crate::net::NetError> {
        crate::net::clients::build(client_builder()).map(Self)
    }

    /// Over `client`, which a test has told what to trust.
    #[cfg(feature = "testing")]
    pub fn over(client: reqwest::Client) -> Self {
        Self(client)
    }
}

impl Http for Documents {
    async fn send(&self, request: Request<Vec<u8>>) -> Result<Response<Vec<u8>>, HttpError> {
        let request = reqwest::Request::try_from(request).map_err(HttpError::malformed)?;
        let answer = self.0.execute(request).await.map_err(unanswered)?;
        let mut response = Response::new(Vec::new());
        *response.status_mut() = answer.status();
        *response.headers_mut() = answer.headers().clone();
        *response.body_mut() =
            body_up_to(answer, DOCUMENT_LIMIT)
                .await
                .map_err(|why| match why {
                    BodyError::TooLarge(_) => HttpError::TooLarge,
                    BodyError::Read(why) => unanswered(why),
                })?;
        Ok(response)
    }
}

/// A server that was not there, or did not answer in time, is told from one that answered with
/// something that is not HTTP.
fn unanswered(why: reqwest::Error) -> HttpError {
    if why.is_timeout() {
        HttpError::TimedOut
    } else if why.is_connect() {
        HttpError::unreachable(why)
    } else {
        HttpError::malformed(why)
    }
}
