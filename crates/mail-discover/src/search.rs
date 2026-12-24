//! The search for an address's servers: every source in order, stopping at the first usable answer.
//!
//! 1. The providers, built in or the person's own, when one lists the address's domain: nothing is asked at all.
//! 2. The domain's own autoconfig document, its `.well-known` path, then the ISPDB's.
//! 3. RFC 6186 SRV records.
//! 4. The MX records: a provider whose exchanger it is, or the ISPDB's document for the operator of
//!    the exchanger.
//!
//! No question is asked here. [`search`] is a function of the [`Answers`] had so far: it comes to a
//! result, or to the questions whose answers it needs next. The caller asks them, adds what it
//! heard, and calls again. Nothing is sent to a server that is found: the result is shown first.

use crate::document::{self, ispdb_url};
use crate::found::{Failed, Found, Gap, Source};
use crate::host::domain_of;
use crate::records::{self, Mx, Service, Srv};
use crate::servers::{Accept, Servers};
use crate::table::{PersonalMicrosoft, preset_at};
use jiff::Timestamp;
use mail_domain::Retry;
use mail_domain::providers::Providers;
use std::collections::BTreeMap;
use std::fmt;

/// Something to ask the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// Fetch this `https:` URL.
    Document(String),
    /// The SRV records of this name.
    Srv(String),
    /// The MX records of this domain.
    Mx(String),
}

/// A question, and what was heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Document(String, Result<Page, Silence>),
    Srv(String, Result<Vec<Srv>, Silence>),
    Mx(String, Result<Vec<Mx>, Silence>),
}

/// What a server sent for a URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Why a question has no answer to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Silence {
    /// The source answered: there is nothing there.
    Nothing,
    /// No answer: DNS, the connection or TLS failed, or it timed out.
    Unreachable,
    /// An answer nobody can read: too long, or not HTTP.
    Unreadable,
}

/// Everything heard so far.
#[derive(Debug, Clone, Default)]
pub struct Answers {
    documents: BTreeMap<String, Result<Page, Silence>>,
    srv: BTreeMap<String, Result<Vec<Srv>, Silence>>,
    mx: BTreeMap<String, Result<Vec<Mx>, Silence>>,
}

impl Extend<Answer> for Answers {
    fn extend<T: IntoIterator<Item = Answer>>(&mut self, answers: T) {
        for answer in answers {
            match answer {
                Answer::Document(url, heard) => {
                    self.documents.insert(url, heard);
                }
                Answer::Srv(name, heard) => {
                    self.srv.insert(name, heard);
                }
                Answer::Mx(domain, heard) => {
                    self.mx.insert(domain, heard);
                }
            }
        }
    }
}

/// Where a search is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// These are to be answered, in any order or all at once.
    Ask(Vec<Question>),
    /// Boxed: a configuration is far larger than a few questions.
    Done(Result<Box<Found>, Failed>),
}

/// The questions a search cannot go on without.
struct Needs(Vec<Question>);

/// What the search for `address`'s servers comes to, given `answers`, with `providers` known.
///
/// - A server that needs STARTTLS is a miss and the next source is asked; a domain whose every
///   source ends so is told ([`Gap::StartTlsOnly`]) and can be set up by hand.
/// - A document whose servers take OAuth2 only, of no issuer mailo reads mail through, is a miss
///   too, never a password plan.
/// - A POP3 server serves when a source names no IMAP one.
pub fn search(
    address: &str,
    providers: &Providers,
    microsoft: PersonalMicrosoft,
    now: Timestamp,
    answers: &Answers,
) -> Step {
    let Some(domain) = domain_of(address) else {
        let mut tried = Tried::default();
        tried.miss(address, Miss::Malformed);
        return Step::Done(Err(tried.failed(address)));
    };
    let search = Search {
        address,
        domain,
        providers,
        microsoft,
        now,
        answers,
    };
    match search.run() {
        Ok(result) => Step::Done(result.map(Box::new)),
        Err(Needs(questions)) => Step::Ask(questions),
    }
}

struct Search<'a> {
    address: &'a str,
    domain: String,
    providers: &'a Providers,
    microsoft: PersonalMicrosoft,
    now: Timestamp,
    answers: &'a Answers,
}

impl Search<'_> {
    fn run(&self) -> Result<Result<Found, Failed>, Needs> {
        if let Some((provider, claim)) = self.providers.claiming(&self.domain) {
            let source = Source::Provider {
                label: provider.label().to_owned(),
            };
            let preset = preset_at(
                provider,
                Some(claim),
                self.address,
                self.microsoft,
                self.now,
            );
            return Ok(preset.map(|preset| Found { source, preset }));
        }
        let mut tried = Tried::default();
        if let Some(found) = self.sources(Accept::Implicit, &mut tried)? {
            return Ok(found);
        }
        let failed = tried.failed(self.address);
        if matches!(failed, Failed::Unreachable { .. }) {
            return Ok(Err(failed));
        }
        // Were servers that need STARTTLS the reason? Read again taking them, only to say so (and
        // to take the issuer's preset where such a document leads to one).
        Ok(match self.sources(Accept::StartTls, &mut tried)? {
            Some(Ok(found)) => Ok(found),
            Some(Err(
                starttls @ Failed::NoServers {
                    gap: Gap::StartTlsOnly,
                    ..
                },
            )) => Err(starttls),
            _ => Err(failed),
        })
    }

    /// The first source with servers `accept` takes, and the account they make.
    fn sources(
        &self,
        accept: Accept,
        tried: &mut Tried,
    ) -> Result<Option<Result<Found, Failed>>, Needs> {
        for url in document::urls(&self.domain, self.address) {
            if let Some(servers) = self.document(&url, accept, tried)? {
                return Ok(Some(self.found(Source::Autoconfig, &servers)));
            }
        }
        if let Some(servers) = self.srv(accept, tried)? {
            return Ok(Some(self.found(Source::Srv, &servers)));
        }
        self.exchanger(accept, tried)
    }

    fn found(&self, source: Source, servers: &Servers) -> Result<Found, Failed> {
        let preset = servers.preset(self.address, self.microsoft, self.now)?;
        Ok(Found { source, preset })
    }

    fn document(
        &self,
        url: &str,
        accept: Accept,
        tried: &mut Tried,
    ) -> Result<Option<Servers>, Needs> {
        let heard = self
            .answers
            .documents
            .get(url)
            .ok_or_else(|| Needs(vec![Question::Document(url.to_owned())]))?;
        let miss = match heard {
            Err(silence) => Miss::from(*silence),
            Ok(page) => match (page.status, std::str::from_utf8(&page.body)) {
                (404 | 410, _) => Miss::Absent,
                (200..=299, Ok(text)) => match document::servers(text, self.address, accept) {
                    Ok(Some(servers)) => return Ok(Some(servers)),
                    Ok(None) => Miss::Unusable,
                    Err(document::NotAConfiguration) => Miss::Malformed,
                },
                _ => Miss::Malformed,
            },
        };
        tried.miss(url, miss);
        Ok(None)
    }

    fn srv(&self, accept: Accept, tried: &mut Tried) -> Result<Option<Servers>, Needs> {
        let heard = |service: Service| self.answers.srv.get(&service.name(&self.domain));
        let unasked: Vec<Question> = Service::ALL
            .into_iter()
            .filter(|service| heard(*service).is_none())
            .map(|service| Question::Srv(service.name(&self.domain)))
            .collect();
        if !unasked.is_empty() {
            return Err(Needs(unasked));
        }
        let records = |service| match heard(service) {
            Some(Ok(records)) => records.as_slice(),
            // A name with no answer is taken as one with no records, unless none had any.
            Some(Err(_)) | None => &[],
        };
        let servers = records::servers(records, self.address, accept);
        if servers.is_none() {
            let down = Service::ALL
                .into_iter()
                .all(|service| matches!(heard(service), Some(Err(Silence::Unreachable))));
            tried.miss(
                format_args!("SRV records for {}", self.domain),
                if down {
                    Miss::Unreachable
                } else {
                    Miss::Absent
                },
            );
        }
        Ok(servers)
    }

    fn exchanger(
        &self,
        accept: Accept,
        tried: &mut Tried,
    ) -> Result<Option<Result<Found, Failed>>, Needs> {
        let asked = format!("MX {}", self.domain);
        let heard = self
            .answers
            .mx
            .get(&self.domain)
            .ok_or_else(|| Needs(vec![Question::Mx(self.domain.clone())]))?;
        let hosts = match heard {
            Ok(records) => records::exchangers(records),
            Err(silence) => {
                tried.miss(asked, Miss::from(*silence));
                return Ok(None);
            }
        };
        let provider = self.providers.iter().find_map(|provider| {
            let host = hosts.iter().find(|host| provider.receives_at(host))?;
            Some((provider, host))
        });
        if let Some((provider, host)) = provider {
            let source = Source::ProviderMx {
                label: provider.label().to_owned(),
                exchanger: host.clone(),
            };
            let preset = preset_at(provider, None, self.address, self.microsoft, self.now);
            return Ok(Some(preset.map(|preset| Found { source, preset })));
        }
        for operator in hosts
            .first()
            .map(|host| records::operators(host, &self.domain))
            .into_iter()
            .flatten()
        {
            if let Some(servers) = self.document(&ispdb_url(&operator), accept, tried)? {
                return Ok(Some(self.found(Source::MxAutoconfig, &servers)));
            }
        }
        tried.miss(asked, Miss::Absent);
        Ok(None)
    }
}

/// Why one source gave nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Miss {
    Absent,
    Unreachable,
    /// An answer that is not a configuration.
    Malformed,
    /// A configuration that names no server this client can use.
    Unusable,
}

impl From<Silence> for Miss {
    fn from(silence: Silence) -> Self {
        match silence {
            Silence::Nothing => Miss::Absent,
            Silence::Unreachable => Miss::Unreachable,
            Silence::Unreadable => Miss::Malformed,
        }
    }
}

/// Every source asked in vain, so the user sees what was.
#[derive(Debug, Clone, Default)]
struct Tried(Vec<(String, Miss)>);

impl Tried {
    fn miss(&mut self, what: impl fmt::Display, miss: Miss) {
        self.0.push((what.to_string(), miss));
    }

    fn failed(&self, address: &str) -> Failed {
        if self.offline() {
            Failed::Unreachable {
                address: address.to_owned(),
                retry: Retry::Now,
                why: self.to_string(),
            }
        } else {
            Failed::no_servers(address, Gap::Nothing, self)
        }
    }

    /// Nothing answered at all: most likely this computer is offline.
    fn offline(&self) -> bool {
        self.0.iter().all(|(_, miss)| *miss == Miss::Unreachable)
    }
}

impl fmt::Display for Tried {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.offline() {
            "could not reach anything to ask; is this computer offline?"
        } else {
            "no usable configuration was found"
        })?;
        self.0.iter().try_for_each(|(what, miss)| {
            let why = match miss {
                Miss::Absent => "nothing there",
                Miss::Unreachable => "no answer",
                Miss::Malformed => "not a configuration",
                Miss::Unusable => "names no usable server",
            };
            write!(f, "\n  {what}: {why}")
        })
    }
}

#[cfg(test)]
mod tests;
