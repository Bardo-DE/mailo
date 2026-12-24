//! What a domain's DNS says of its mail: RFC 6186 and RFC 8314 SRV records, and MX records.

use crate::host::host;
use crate::servers::{Accept, Server, Servers};
use mail_domain::Tls;

/// An SRV record, as DNS has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Srv {
    /// Lower is tried first.
    pub priority: u16,
    /// Among equals, the share of tries.
    pub weight: u16,
    pub port: u16,
    pub target: String,
}

/// An MX record, as DNS has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mx {
    /// Lower is preferred.
    pub preference: u16,
    pub host: String,
}

/// The SRV names that say where a domain's mail is.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Service {
    Imaps,
    Imap,
    Pop3s,
    Submissions,
    Submission,
}

impl Service {
    pub(crate) const ALL: [Service; 5] = [
        Service::Imaps,
        Service::Imap,
        Service::Pop3s,
        Service::Submissions,
        Service::Submission,
    ];

    pub(crate) fn name(self, domain: &str) -> String {
        let label = match self {
            Service::Imaps => "_imaps",
            Service::Imap => "_imap",
            Service::Pop3s => "_pop3s",
            Service::Submissions => "_submissions",
            Service::Submission => "_submission",
        };
        format!("{label}._tcp.{domain}")
    }
}

/// The servers the records of each [`Service`] (`records`) give `address`. The names that mean
/// STARTTLS serve only where the others have nothing. The login is the whole address: DNS says
/// nothing about it.
pub(crate) fn servers<'a>(
    records: impl Fn(Service) -> &'a [Srv],
    address: &str,
    accept: Accept,
) -> Option<Servers> {
    let best = |service, tls| {
        best(records(service)).map(|(host, port)| Server::new(host, port, tls, address.to_owned()))
    };
    let either = |implicit, upgrading| {
        best(implicit, Tls::Implicit).or_else(|| match accept {
            Accept::Implicit => None,
            Accept::StartTls => best(upgrading, Tls::StartTlsRequired),
        })
    };
    Servers::of(
        either(Service::Imaps, Service::Imap),
        best(Service::Pop3s, Tls::Implicit),
        either(Service::Submissions, Service::Submission),
        None,
    )
}

/// The preferred target of a service: the lowest priority, then the highest weight, then the name.
/// Deterministic, where RFC 2782 picks among equals at random, because the result is shown and
/// asked about and must not change between asking and answering. A target of `.` or a port of 0
/// says the service is decidedly not offered.
fn best(records: &[Srv]) -> Option<(String, u16)> {
    records
        .iter()
        .filter(|record| record.port != 0)
        .filter_map(|record| Some((record, host(&record.target)?)))
        .min_by(|(a, a_host), (b, b_host)| {
            (a.priority, b.weight, a_host).cmp(&(b.priority, a.weight, b_host))
        })
        .map(|(record, host)| (host, record.port))
}

/// The hosts mail for the domain goes to, most preferred first, ties by name. RFC 7505's null MX
/// (`.`), which says the domain takes no mail, is no host.
pub(crate) fn exchangers(records: &[Mx]) -> Vec<String> {
    let mut hosts: Vec<(u16, String)> = records
        .iter()
        .filter_map(|record| Some((record.preference, host(&record.host)?)))
        .collect();
    hosts.sort();
    hosts.into_iter().map(|(_, host)| host).collect()
}

/// The domains whose ISPDB document may describe the operator of `exchanger`: its parents, nearest
/// first, down to two labels, and never `domain` itself, whose own was asked for already.
pub(crate) fn operators(exchanger: &str, domain: &str) -> Vec<String> {
    std::iter::successors(Some(exchanger), |host| Some(host.split_once('.')?.1))
        .skip(1)
        .filter(|parent| parent.contains('.') && *parent != domain)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests;
