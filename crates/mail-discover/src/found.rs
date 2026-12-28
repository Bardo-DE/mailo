//! What looking an address up comes to: a configuration and where it came from, or why there is
//! none.

use crate::host::domain_of;
use mail_domain::presets::Preset;
use mail_domain::providers::Providers;
use mail_domain::{Incoming, Outgoing, Retry};
use std::fmt;
use std::net::IpAddr;

/// Where a configuration came from, which is what the user is asked to trust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The provider table lists the address's domain.
    Provider { label: String },
    /// The domain's mail exchanger is one of a provider in the table.
    ProviderMx {
        label: String,
        /// The MX host that gave it away.
        exchanger: String,
    },
    /// The domain's own autoconfig document, or the public ISPDB's for it.
    Autoconfig,
    /// RFC 6186 SRV records in the domain's DNS.
    Srv,
    /// The ISPDB's document for the operator of the domain's mail exchanger.
    MxAutoconfig,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Provider { label } => write!(f, "from the provider list ({label})"),
            Source::ProviderMx { label, exchanger } => write!(
                f,
                "via MX → {label} (mail for the domain goes to {exchanger})"
            ),
            Source::Autoconfig => f.write_str("from autoconfig"),
            Source::Srv => f.write_str("from DNS SRV"),
            Source::MxAutoconfig => f.write_str("via MX, from the Thunderbird ISPDB"),
        }
    }
}

/// A configuration, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub source: Source,
    pub preset: Preset,
}

/// How far the servers found can be believed, by how they were learnt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A secret may go to them: they came from the provider table or a document fetched over
    /// https, or every host DNS named is the address's own domain's or a listed provider's.
    Vouched,
    /// Unsigned DNS named a host nobody answers for: the person is shown the servers, and says
    /// yes, before a secret goes there (RFC 6186 §6).
    Unvouched,
}

impl Found {
    /// Whether these servers need a yes before a secret goes to them, with `providers` known.
    pub fn standing(&self, providers: &Providers) -> Standing {
        match self.source {
            Source::Provider { .. } | Source::ProviderMx { .. } | Source::Autoconfig => {
                Standing::Vouched
            }
            // SRV records name the servers, and an MX record chose whose document was read.
            Source::Srv | Source::MxAutoconfig => {
                let plan = &self.preset.plan;
                let incoming = match &plan.incoming {
                    Incoming::Imap(at) | Incoming::Pop3 { endpoint: at, .. } => Some(&at.host),
                    Incoming::Jmap { .. } | Incoming::Graph | Incoming::Local => None,
                };
                let outgoing = match &plan.outgoing {
                    Outgoing::Smtp(at) => Some(&at.host),
                    Outgoing::Jmap | Outgoing::Graph | Outgoing::Nowhere => None,
                };
                let own = domain_of(&plan.address);
                let own = own.as_deref().and_then(psl::domain_str);
                let answered_for = |host: &String| {
                    // An address has no registered domain, though its last labels look like one.
                    let its_own = host.parse::<IpAddr>().is_err()
                        && own.is_some()
                        && psl::domain_str(host) == own;
                    its_own || providers.iter().any(|provider| provider.serves_at(host))
                };
                match incoming.into_iter().chain(outgoing).all(answered_for) {
                    true => Standing::Vouched,
                    false => Standing::Unvouched,
                }
            }
        }
    }
}

/// What a domain's servers were missing, as far as the search could tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gap {
    /// Nothing usable, and no more to say.
    Nothing,
    /// Servers were published, but only ones that upgrade with STARTTLS, which this client
    /// does not use.
    StartTlsOnly,
    /// A personal Microsoft mailbox, which no longer takes a password.
    PersonalMicrosoft,
}

/// Why a lookup found no servers: what a caller can act on, before any wording.
///
/// A front-end words it for itself: the window matches on the variants, and the command line adds
/// how to name the servers by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// The sources answered, and none named servers this client can use.
    NoServers {
        address: String,
        gap: Gap,
        /// Every step tried and what came of it, or why what was found cannot be used.
        tried: String,
    },
    /// Nothing answered at all: most likely this computer is offline.
    Unreachable {
        address: String,
        /// Whether trying again can help.
        retry: Retry,
        why: String,
    },
    /// The lookup could not be set up: no async runtime, no HTTP client, no resolver.
    Broken(String),
}

impl Failed {
    pub(crate) fn no_servers(address: &str, gap: Gap, tried: impl fmt::Display) -> Self {
        Failed::NoServers {
            address: address.to_owned(),
            gap,
            tried: tried.to_string(),
        }
    }
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failed::Broken(why) => f.write_str(why),
            Failed::NoServers {
                address,
                tried: why,
                ..
            }
            | Failed::Unreachable { address, why, .. } => {
                write!(f, "could not find servers for {address}: {why}")
            }
        }
    }
}

impl std::error::Error for Failed {}
