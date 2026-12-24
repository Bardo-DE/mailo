//! The servers a document or DNS named, and the account they make.

use crate::found::{Failed, Gap};
use crate::table::{PersonalMicrosoft, preset_of};
use jiff::Timestamp;
use mail_domain::presets::{self, Manual, ManualPop3, Preset};
use mail_domain::providers::Provider;
use mail_domain::{AuthPlan, Endpoint, SaslMech, Tls, Username};

/// Which servers a search takes for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Accept {
    /// Implicit TLS only: an upgrade is strippable, and a cleartext password is a cleartext
    /// password.
    Implicit,
    /// STARTTLS too, where there is no implicit one: only to say that this is all a domain offers.
    StartTls,
}

impl Accept {
    /// The securities taken, best first.
    pub(crate) fn socket_order(self) -> &'static [Tls] {
        match self {
            Accept::Implicit => &[Tls::Implicit],
            Accept::StartTls => &[Tls::Implicit, Tls::StartTlsRequired],
        }
    }
}

/// A server, and the name to log in to it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Server {
    pub at: Endpoint,
    pub login: String,
}

impl Server {
    pub(crate) fn new(host: String, port: u16, tls: Tls, login: String) -> Self {
        Self {
            at: Endpoint { host, port, tls },
            login,
        }
    }
}

/// Where mail is read from: IMAP, or POP3 when no IMAP server will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Incoming {
    Imap(Server),
    Pop3(Server),
}

/// A whole mail service, as one source named it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Servers {
    pub incoming: Incoming,
    pub smtp: Server,
    /// The provider whose tokens these servers take, when it is one mailo reads mail through.
    pub issuer: Option<&'static Provider>,
}

impl Servers {
    /// `None` when a side is missing.
    pub(crate) fn of(
        imap: Option<Server>,
        pop3: Option<Server>,
        smtp: Option<Server>,
        issuer: Option<&'static Provider>,
    ) -> Option<Self> {
        Some(Self {
            incoming: imap
                .map(Incoming::Imap)
                .or_else(|| pop3.map(Incoming::Pop3))?,
            smtp: smtp?,
            issuer,
        })
    }

    /// The account these servers make.
    ///
    /// OAuth comes first, and then the issuer's own preset whole: its scopes and capabilities
    /// were measured and a document's were not. Otherwise a password, over implicit TLS; where a
    /// server offers less, the result says so, and the account can be set up by hand.
    pub(crate) fn preset(
        &self,
        address: &str,
        microsoft: PersonalMicrosoft,
        now: Timestamp,
    ) -> Result<Preset, Failed> {
        if let Some(provider) = self.issuer {
            return preset_of(provider, address, microsoft, now);
        }
        let (kind, incoming) = match &self.incoming {
            Incoming::Imap(server) => ("IMAP", server),
            Incoming::Pop3(server) => ("POP3", server),
        };
        if [incoming, &self.smtp]
            .iter()
            .any(|server| server.at.tls != Tls::Implicit)
        {
            return Err(Failed::no_servers(
                address,
                Gap::StartTlsOnly,
                format_args!(
                    "the servers offered use only STARTTLS or no TLS: {}, {}",
                    said(kind, &incoming.at),
                    said("SMTP", &self.smtp.at)
                ),
            ));
        }
        let smtp = self.smtp.at.clone();
        let mut preset = match &self.incoming {
            Incoming::Imap(server) => presets::manual(
                address,
                &Manual {
                    imap: server.at.clone(),
                    smtp,
                    login: None,
                },
                now,
            ),
            Incoming::Pop3(server) => presets::manual_pop3(
                address,
                &ManualPop3 {
                    pop3: server.at.clone(),
                    smtp,
                    login: None,
                },
            ),
        };
        // One login for both directions, which is what `AuthPlan` holds: the incoming server's,
        // since that is the one used first and the one a wrong name shows up on.
        preset.plan.auth = AuthPlan::Password {
            username: username(&incoming.login, address),
            sasl: vec![SaslMech::Plain],
        };
        Ok(preset)
    }
}

/// A server as the user is shown it: `IMAP host:port (STARTTLS)`.
fn said(kind: &str, at: &Endpoint) -> String {
    let tls = match at.tls {
        Tls::Implicit => "SSL",
        Tls::StartTlsRequired => "STARTTLS",
        Tls::Plaintext => "no TLS",
    };
    format!("{kind} {}:{} ({tls})", at.host, at.port)
}

/// A login as a [`Username`]: the whole address, the part before the `@`, or a name of its own.
fn username(login: &str, address: &str) -> Username {
    let local = address.rsplit_once('@').map_or(address, |(local, _)| local);
    if login.is_empty() || login.eq_ignore_ascii_case(address) {
        Username::SameAsAddress
    } else if login == local {
        Username::LocalPart
    } else {
        Username::Literal(login.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_is_the_address_the_local_part_or_a_name_of_its_own() {
        for (login, want) in [
            ("", Username::SameAsAddress),
            ("me@example.test", Username::SameAsAddress),
            ("ME@example.test", Username::SameAsAddress),
            ("me", Username::LocalPart),
            ("mailbox17", Username::Literal("mailbox17".to_owned())),
        ] {
            assert_eq!(username(login, "me@example.test"), want, "{login:?}");
        }
    }
}
