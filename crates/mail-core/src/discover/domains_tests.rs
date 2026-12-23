//! What an address comes to, for every domain a provider file lists and for a spread of real ones.
//!
//! `testdata/outcomes.txt` is the answer mailo gives, one line an address: which source gave it,
//! both servers with their security, and the sign-in. `testdata/heard.json` is what the network
//! said when each domain was asked (2026-12-24): the servers each configuration document named,
//! the SRV and MX records, and what did not answer. Neither names a type of the search that reads
//! them, so another search is held to the same answers.
//!
//! The documents are the facts of the ones heard, written again in the format's least form; a
//! document's own text is its publisher's.

use super::*;
use account_discover::{DnsError, MxRecord, SrvRecord};
use account_provider::DomainName;
use futures_util::StreamExt as _;
use http_core::HttpError;
use http_core::http::{Request, Response};
use mail_domain::{AuthPlan, Endpoint, HttpAuth, Incoming, OAuthIssuer, Outgoing, Tls, Username};
use serde_json::Value;
use std::collections::BTreeMap;

const OUTCOMES: &str = include_str!("testdata/outcomes.txt");
const HEARD: &str = include_str!("testdata/heard.json");

fn now() -> Timestamp {
    "2026-12-24T12:00:00Z".parse().expect("a time")
}

/// The network as one domain's lookup heard it, or, for a domain not recorded, only the mail
/// exchanger it is given. A URL that is not here is a 404 and a name that is not here has no
/// records, which is also what the recording leaves out.
struct Heard(BTreeMap<String, Value>);

impl Http for Heard {
    async fn send(&self, request: Request<Vec<u8>>) -> Result<Response<Vec<u8>>, HttpError> {
        let url = request.uri().to_string();
        let (status, body) = match self.0.get(&url) {
            None => (404, ""),
            Some(said) => match said["fault"].as_str() {
                Some("timed out") => return Err(HttpError::TimedOut),
                Some("response too large") => return Err(HttpError::TooLarge),
                Some("unreachable") => return Err(HttpError::Unreachable(None)),
                Some(other) => panic!("{url}: a fault with no replay: {other}"),
                None => (
                    said["status"].as_u64().expect("a status"),
                    said["body"].as_str().expect("a body"),
                ),
            },
        };
        Ok(Response::builder()
            .status(u16::try_from(status).expect("a status"))
            .body(body.as_bytes().to_vec())
            .expect("a response"))
    }
}

impl Heard {
    /// The records under `name`: each a list of its numbers and, last, its host.
    fn records(&self, name: &str) -> Result<Vec<(Vec<u16>, DomainName)>, DnsError> {
        let Some(said) = self.0.get(name) else {
            return Err(DnsError::NoRecords);
        };
        let Some(records) = said.as_array() else {
            return Err(DnsError::Unreachable);
        };
        Ok(records
            .iter()
            .map(|record| {
                let (host, numbers) = record
                    .as_array()
                    .and_then(|r| r.split_last())
                    .expect("a record");
                let host = DomainName::parse(host.as_str().expect("a host")).expect("a name");
                let numbers = numbers
                    .iter()
                    .map(|n| u16::try_from(n.as_u64().expect("a number")).expect("16 bits"))
                    .collect();
                (numbers, host)
            })
            .collect())
    }
}

impl Dns for Heard {
    async fn srv(&self, name: &str) -> Result<Vec<SrvRecord>, DnsError> {
        let records = self.records(&format!("srv {name}"))?;
        Ok(records
            .into_iter()
            .map(|(numbers, target)| SrvRecord {
                priority: numbers[0],
                weight: numbers[1],
                port: numbers[2],
                target,
            })
            .collect())
    }

    async fn mx(&self, domain: &DomainName) -> Result<Vec<MxRecord>, DnsError> {
        let records = self.records(&format!("mx {}", domain.as_str()))?;
        Ok(records
            .into_iter()
            .map(|(numbers, host)| MxRecord {
                preference: numbers[0],
                host,
            })
            .collect())
    }
}

fn endpoint(at: &Endpoint) -> String {
    let tls = match at.tls {
        Tls::Implicit => "tls",
        Tls::StartTlsRequired => "starttls",
        Tls::Plaintext => "plaintext",
    };
    format!("{}:{} {tls}", at.host, at.port)
}

/// An answer as `outcomes.txt` writes it.
fn written(answer: &Result<Found, Failed>) -> String {
    let found = match answer {
        Ok(found) => found,
        Err(Failed::NoServers { gap, .. }) => {
            return match gap {
                Gap::Nothing => "none".to_owned(),
                Gap::StartTlsOnly => "none, starttls only".to_owned(),
                Gap::PersonalMicrosoft => "none, a personal microsoft mailbox".to_owned(),
            };
        }
        Err(Failed::Unreachable { .. }) => return "unreachable".to_owned(),
        Err(Failed::Broken(why)) => panic!("{why}"),
    };
    let plan = &found.preset.plan;
    let incoming = match &plan.incoming {
        Incoming::Imap(at) => format!("imap {}", endpoint(at)),
        Incoming::Pop3 { endpoint: at, .. } => format!("pop3 {}", endpoint(at)),
        Incoming::Graph => "graph".to_owned(),
        Incoming::Jmap { session, auth } => match auth {
            HttpAuth::Basic => format!("jmap {session} basic"),
            HttpAuth::Bearer => format!("jmap {session} bearer"),
        },
        Incoming::Local => "local".to_owned(),
    };
    let outgoing = match &plan.outgoing {
        Outgoing::Smtp(at) => format!("smtp {}", endpoint(at)),
        Outgoing::Graph => "graph".to_owned(),
        Outgoing::Jmap => "jmap".to_owned(),
        Outgoing::Nowhere => "nowhere".to_owned(),
    };
    let auth = match &plan.auth {
        AuthPlan::OAuth { issuer, scopes } => {
            let issuer = match issuer {
                OAuthIssuer::Google => "google",
                OAuthIssuer::Microsoft => "microsoft",
            };
            format!("oauth {issuer} {}", scopes.join(" "))
        }
        AuthPlan::Password { username, sasl } => {
            let login = match username {
                Username::SameAsAddress => "address".to_owned(),
                Username::LocalPart => "local part".to_owned(),
                Username::Literal(name) => format!("{name:?}"),
            };
            format!("password as {login} {sasl:?}")
        }
    };
    format!("{} | {incoming} | {outgoing} | {auth}", found.source)
}

/// Each line's address, the mail exchanger its domain is given, if any, and its answer.
fn lines() -> impl Iterator<Item = (&'static str, Option<&'static str>, &'static str)> {
    OUTCOMES
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (asked, answer) = line.split_once(" => ").expect("an address and its answer");
            match asked.split_once(" at ") {
                Some((address, exchanger)) => (address, Some(exchanger), answer),
                None => (asked, None, answer),
            }
        })
}

#[tokio::test]
async fn every_domain_comes_to_the_servers_it_is_written_down_with() {
    let _held = super::tests::PERSONAL_JUDGE.lock().await;
    let mut recorded: BTreeMap<String, BTreeMap<String, Value>> =
        serde_json::from_str(HEARD).expect("the recording");
    let mut wrong = Vec::new();
    for (address, exchanger, want) in lines() {
        let (_, domain) = address.split_once('@').expect("an address");
        let heard = match exchanger {
            Some(host) => {
                BTreeMap::from([(format!("mx {domain}"), serde_json::json!([[10, host]]))])
            }
            // A domain a provider file lists asks nothing, so none is recorded for it.
            None => recorded.remove(domain).unwrap_or_default(),
        };
        let net = Heard(heard);
        let got = written(&run(&net, &net, address, now()).await);
        if got != want {
            let at = exchanger.map(|h| format!(" at {h}")).unwrap_or_default(); // no exchanger, no words for one
            wrong.push(format!("{address}{at} => {got}"));
        }
    }
    assert!(wrong.is_empty(), "now:\n{}", wrong.join("\n"));
    assert!(
        recorded.is_empty(),
        "recorded, and not asked: {:?}",
        recorded.keys()
    );
}

/// The table has a line for each domain and each mail exchanger a provider file claims, so a file
/// that is moved or rewritten cannot lose one unseen.
#[test]
fn every_domain_and_exchanger_a_provider_file_claims_is_in_the_table() {
    let known: Vec<_> = lines()
        .map(|(address, exchanger, _)| {
            let (_, domain) = address.split_once('@').expect("an address");
            (domain, exchanger)
        })
        .collect();
    for spec in providers::set().specs() {
        for domain in &spec.matching.domains {
            assert!(known.contains(&(domain.as_str(), None)), "{domain:?}");
        }
        for (suffixes, exchangers) in [
            (&spec.matching.domain_suffixes, false),
            (&spec.matching.mx_suffixes, true),
        ] {
            for suffix in suffixes {
                let under = format!(".{}", suffix.as_str());
                assert!(
                    known.iter().any(|(domain, exchanger)| if exchangers {
                        exchanger.is_some_and(|host| host.ends_with(&under))
                    } else {
                        exchanger.is_none() && domain.ends_with(&under)
                    }),
                    "{suffix:?}"
                );
            }
        }
    }
}

/// The same answers from the network as it is today. A domain that moved its servers fails here,
/// and `outcomes.txt` and `heard.json` are what to correct.
#[tokio::test]
#[ignore = "live: looks up every domain in the table"]
async fn every_domain_still_comes_to_them_over_the_network() {
    let wrong: Vec<String> =
        futures_util::stream::iter(lines().filter(|(_, exchanger, _)| exchanger.is_none()))
            .map(|(address, _, want)| async move {
                let got = written(&search(address, now()).await);
                (got != want).then(|| format!("{address} => {got}"))
            })
            // A few at a time, so a slow domain is not taken for one that moved.
            .buffered(8)
            .filter_map(std::future::ready)
            .collect()
            .await;
    assert!(wrong.is_empty(), "now:\n{}", wrong.join("\n"));
}
