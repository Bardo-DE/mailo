//! Servers typed by hand, for an address whose domain publishes none: IMAP or POP3 with SMTP, or
//! a JMAP session.
//!
//! The form is typed: a JMAP form has no outgoing server to hold, and no field is looked up by
//! name. Hosts start as guesses at the address's domain, and a port follows the protocol and the
//! security until the person types one that is not a usual one.

use mail_domain::presets::{self, Manual, ManualPop3};
use mail_domain::{AccountPlan, AuthPlan, Endpoint, HttpAuth, Incoming, Outgoing, Tls, Username};
use mail_logic::account::Setup;
use mail_logic::password::Password;

/// How a server speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Protocol {
    Imap,
    Pop3,
    Jmap,
}

impl Protocol {
    /// Every protocol, in the order the form offers them.
    pub const ALL: [Protocol; 3] = [Protocol::Imap, Protocol::Pop3, Protocol::Jmap];
}

/// How mail is read from a server that has SMTP beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receives {
    Imap,
    Pop3,
}

impl Receives {
    /// The label a guessed host starts with.
    fn label(self) -> &'static str {
        match self {
            Receives::Imap => "imap",
            Receives::Pop3 => "pop",
        }
    }
}

/// How a connection is secured. One that is not is never offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Security {
    /// From the first byte.
    Tls,
    /// After connecting; a server that will not is refused.
    StartTls,
}

impl Security {
    /// Every security, in the order the form offers them.
    pub const ALL: [Security; 2] = [Security::Tls, Security::StartTls];

    /// The security of a found server. One with none is not found, and is read as TLS here.
    fn of(tls: Tls) -> Security {
        match tls {
            Tls::Implicit | Tls::Plaintext => Security::Tls,
            Tls::StartTlsRequired => Security::StartTls,
        }
    }

    fn tls(self) -> Tls {
        match self {
            Security::Tls => Tls::Implicit,
            Security::StartTls => Tls::StartTlsRequired,
        }
    }
}

/// Which of the two servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Incoming,
    Outgoing,
}

/// One server as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub host: String,
    pub security: Security,
    /// `None` follows the usual port.
    port: Option<String>,
}

impl Hop {
    fn guessed(label: &str, domain: Option<&str>) -> Hop {
        Hop {
            host: domain.map_or_else(String::new, |domain| format!("{label}.{domain}")),
            security: Security::Tls,
            port: None,
        }
    }

    /// The server a lookup found, its port following when it is the usual one for it.
    fn found(side: Side, receives: Receives, at: &Endpoint) -> Hop {
        let security = Security::of(at.tls);
        Hop {
            host: at.host.clone(),
            security,
            port: (at.port != usual_port(side, receives, security)).then(|| at.port.to_string()),
        }
    }

    /// This server with a usual port, typed or not, following again.
    fn following(self) -> Hop {
        let port = self.port.filter(|typed| {
            let typed = typed.trim();
            !typed.is_empty() && !typed.parse().is_ok_and(|port| USUAL.contains(&port))
        });
        Hop { port, ..self }
    }
}

/// The ports [`usual_port`] answers with.
const USUAL: [u16; 6] = [993, 995, 143, 110, 465, 587];

/// The port a server usually listens on.
fn usual_port(side: Side, receives: Receives, security: Security) -> u16 {
    match (side, receives, security) {
        (Side::Outgoing, _, Security::Tls) => 465,
        (Side::Outgoing, _, Security::StartTls) => 587,
        (Side::Incoming, Receives::Imap, Security::Tls) => 993,
        (Side::Incoming, Receives::Imap, Security::StartTls) => 143,
        (Side::Incoming, Receives::Pop3, Security::Tls) => 995,
        (Side::Incoming, Receives::Pop3, Security::StartTls) => 110,
    }
}

/// The servers, as their protocol has them.
#[derive(Debug)]
pub enum Servers {
    /// One to read from and one to send through.
    Mail {
        receives: Receives,
        incoming: Hop,
        outgoing: Hop,
    },
    /// One session, sending included.
    Jmap {
        session: String,
        /// An API token, used instead of the password when one is typed.
        token: Password,
    },
}

impl Servers {
    fn guessed(protocol: Protocol, domain: Option<&str>) -> Servers {
        let mail = |receives: Receives| Servers::Mail {
            receives,
            incoming: Hop::guessed(receives.label(), domain),
            outgoing: Hop::guessed("smtp", domain),
        };
        match protocol {
            Protocol::Imap => mail(Receives::Imap),
            Protocol::Pop3 => mail(Receives::Pop3),
            Protocol::Jmap => Servers::Jmap {
                session: domain.map_or_else(String::new, |domain| {
                    format!("https://{domain}/.well-known/jmap")
                }),
                token: Password::default(),
            },
        }
    }
}

/// The form of servers typed by hand.
#[derive(Debug)]
pub struct ServerForm {
    /// The address's domain, which every guess is made from.
    domain: Option<String>,
    pub servers: Servers,
    /// The user name; empty is the address.
    pub login: String,
}

/// A change to one part of the form.
#[derive(Debug)]
pub enum Edit {
    Protocol(Protocol),
    Host(Side, String),
    Security(Side, Security),
    Port(Side, String),
    Session(String),
    Token(Password),
    Login(String),
}

/// A field that can be wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Host(Side),
    Port(Side),
    Session,
    Login,
}

/// What is wrong with a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    /// Nothing is typed and something has to be.
    Missing,
    /// What is typed cannot be right.
    Invalid,
}

/// The first thing wrong with a form, in the order it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Problem {
    pub field: Field,
    pub wrong: Wrong,
}

impl ServerForm {
    /// The form for an address at `domain`, IMAP first.
    pub fn guessed(domain: Option<String>) -> ServerForm {
        ServerForm {
            servers: Servers::guessed(Protocol::Imap, domain.as_deref()),
            domain,
            login: String::new(),
        }
    }

    /// The form holding the servers of `plan`, for the person to read before they are used.
    /// `None` for a plan that has no IMAP or POP3 server with SMTP beside it.
    pub fn found(domain: Option<String>, plan: &AccountPlan) -> Option<ServerForm> {
        let (receives, incoming) = match &plan.incoming {
            Incoming::Imap(at) => (Receives::Imap, at),
            Incoming::Pop3 { endpoint, .. } => (Receives::Pop3, endpoint),
            Incoming::Jmap { .. } | Incoming::Graph | Incoming::Local => return None,
        };
        let Outgoing::Smtp(outgoing) = &plan.outgoing else {
            return None;
        };
        let login = match &plan.auth {
            AuthPlan::Password { username, .. } if *username != Username::SameAsAddress => {
                username.resolve(&plan.address)
            }
            AuthPlan::Password { .. } | AuthPlan::OAuth { .. } => String::new(),
        };
        Some(ServerForm {
            domain,
            servers: Servers::Mail {
                receives,
                incoming: Hop::found(Side::Incoming, receives, incoming),
                outgoing: Hop::found(Side::Outgoing, receives, outgoing),
            },
            login,
        })
    }

    pub fn protocol(&self) -> Protocol {
        match self.servers {
            Servers::Mail {
                receives: Receives::Imap,
                ..
            } => Protocol::Imap,
            Servers::Mail {
                receives: Receives::Pop3,
                ..
            } => Protocol::Pop3,
            Servers::Jmap { .. } => Protocol::Jmap,
        }
    }

    /// The form after `edit`. An edit of a field the protocol does not have changes nothing.
    pub fn edited(self, edit: Edit) -> ServerForm {
        let ServerForm {
            domain,
            servers,
            login,
        } = self;
        let (servers, login) = match (edit, servers) {
            (Edit::Login(login), servers) => (servers, login),
            (Edit::Protocol(protocol), servers) => {
                (spoken(servers, protocol, domain.as_deref()), login)
            }
            (Edit::Session(session), Servers::Jmap { token, .. }) => {
                (Servers::Jmap { session, token }, login)
            }
            (Edit::Token(token), Servers::Jmap { session, .. }) => {
                (Servers::Jmap { session, token }, login)
            }
            (Edit::Host(side, host), servers) => {
                (on_side(servers, side, |hop| Hop { host, ..hop }), login)
            }
            (Edit::Port(side, port), servers) => (
                on_side(servers, side, |hop| Hop {
                    port: Some(port),
                    ..hop
                }),
                login,
            ),
            (Edit::Security(side, security), servers) => (
                on_side(servers, side, |hop| Hop { security, ..hop }.following()),
                login,
            ),
            (Edit::Session(_) | Edit::Token(_), servers @ Servers::Mail { .. }) => (servers, login),
        };
        ServerForm {
            domain,
            servers,
            login,
        }
    }

    /// What the port of `side` shows: what was typed, else the usual one. `None` for JMAP.
    pub fn port(&self, side: Side) -> Option<String> {
        self.hop(side).map(|(receives, hop)| {
            hop.port
                .clone()
                .unwrap_or_else(|| usual_port(side, receives, hop.security).to_string())
        })
    }

    /// The port an empty field stands for. `None` for JMAP.
    pub fn usual_port(&self, side: Side) -> Option<u16> {
        self.hop(side)
            .map(|(receives, hop)| usual_port(side, receives, hop.security))
    }

    fn hop(&self, side: Side) -> Option<(Receives, &Hop)> {
        match (&self.servers, side) {
            (
                Servers::Mail {
                    receives, incoming, ..
                },
                Side::Incoming,
            ) => Some((*receives, incoming)),
            (
                Servers::Mail {
                    receives, outgoing, ..
                },
                Side::Outgoing,
            ) => Some((*receives, outgoing)),
            (Servers::Jmap { .. }, _) => None,
        }
    }

    /// The first thing wrong with the form as typed: what is missing before what is invalid.
    pub fn problem(&self) -> Option<Problem> {
        self.missing()
            .map(|field| Problem {
                field,
                wrong: Wrong::Missing,
            })
            .or_else(|| {
                self.read().err().map(|field| Problem {
                    field,
                    wrong: Wrong::Invalid,
                })
            })
    }

    fn missing(&self) -> Option<Field> {
        let required = match &self.servers {
            Servers::Mail {
                incoming, outgoing, ..
            } => vec![
                (Field::Host(Side::Incoming), &incoming.host),
                (Field::Host(Side::Outgoing), &outgoing.host),
            ],
            Servers::Jmap { session, .. } => vec![(Field::Session, session)],
        };
        required
            .into_iter()
            .find(|(_, text)| text.trim().is_empty())
            .map(|(field, _)| field)
    }

    /// The form read into what it names, or the first field that cannot be right.
    fn read(&self) -> Result<Read, Field> {
        let read = match &self.servers {
            Servers::Mail {
                receives,
                incoming,
                outgoing,
            } => {
                let endpoint = |side, hop| endpoint(side, *receives, hop);
                let login = login(&self.login);
                let (incoming, smtp) = (
                    endpoint(Side::Incoming, incoming)?,
                    endpoint(Side::Outgoing, outgoing)?,
                );
                match receives {
                    Receives::Imap => Read::Imap(Manual {
                        imap: incoming,
                        smtp,
                        login: login?,
                    }),
                    Receives::Pop3 => Read::Pop3(ManualPop3 {
                        pop3: incoming,
                        smtp,
                        login: login?,
                    }),
                }
            }
            Servers::Jmap { session, .. } => Read::Jmap {
                session: session_url(session).ok_or(Field::Session)?,
                login: login(&self.login)?,
            },
        };
        Ok(read)
    }

    /// The form as typed, its token left out: what a sign-in that failed comes back to.
    pub(super) fn kept(&self) -> ServerForm {
        let servers = match &self.servers {
            Servers::Mail {
                receives,
                incoming,
                outgoing,
            } => Servers::Mail {
                receives: *receives,
                incoming: incoming.clone(),
                outgoing: outgoing.clone(),
            },
            Servers::Jmap { session, .. } => Servers::Jmap {
                session: session.clone(),
                token: Password::default(),
            },
        };
        ServerForm {
            domain: self.domain.clone(),
            servers,
            login: self.login.clone(),
        }
    }

    /// What the account at `address` is set up with, and the secret it signs in with: `password`,
    /// or the token typed for JMAP. The form comes back when something in it is wrong.
    pub fn setup(
        self,
        address: &str,
        password: Password,
        now: jiff::Timestamp,
    ) -> Result<(Setup, Password), Box<(ServerForm, Password)>> {
        if self.problem().is_some() {
            return Err(Box::new((self, password)));
        }
        let Ok(read) = self.read() else {
            return Err(Box::new((self, password)));
        };
        let discovered = |preset| Setup::Discovered(Box::new(preset));
        Ok(match (read, self.servers) {
            (Read::Imap(manual), _) => {
                (discovered(presets::manual(address, &manual, now)), password)
            }
            (Read::Pop3(manual), _) => {
                (discovered(presets::manual_pop3(address, &manual)), password)
            }
            (Read::Jmap { session, login }, servers) => {
                let token = match servers {
                    Servers::Jmap { token, .. } if !token.expose().trim().is_empty() => {
                        Some(Password::new(token.expose().trim().to_owned()))
                    }
                    _ => None,
                };
                let auth = match token {
                    Some(_) => HttpAuth::Bearer,
                    None => HttpAuth::Basic,
                };
                let setup = Setup::Jmap {
                    session: Some(session),
                    login,
                    auth,
                };
                (setup, token.unwrap_or(password))
            }
        })
    }
}

/// What a form with nothing wrong in it names.
enum Read {
    Imap(Manual),
    Pop3(ManualPop3),
    Jmap {
        session: String,
        login: Option<String>,
    },
}

/// `servers` in another protocol: IMAP and POP3 keep what was typed, a guessed host moving to the
/// new protocol's label; to and from JMAP nothing carries over.
fn spoken(servers: Servers, protocol: Protocol, domain: Option<&str>) -> Servers {
    let to = match protocol {
        Protocol::Imap => Some(Receives::Imap),
        Protocol::Pop3 => Some(Receives::Pop3),
        Protocol::Jmap => None,
    };
    match (servers, to) {
        (
            Servers::Mail {
                receives,
                incoming,
                outgoing,
            },
            Some(to),
        ) => {
            let host = match incoming.host.strip_prefix(receives.label()) {
                Some(rest) if rest.starts_with('.') => format!("{}{rest}", to.label()),
                _ => incoming.host,
            };
            Servers::Mail {
                receives: to,
                incoming: Hop { host, ..incoming }.following(),
                outgoing: outgoing.following(),
            }
        }
        (jmap @ Servers::Jmap { .. }, None) => jmap,
        _ => Servers::guessed(protocol, domain),
    }
}

/// `servers` with the server of `side` changed; JMAP has none.
fn on_side(servers: Servers, side: Side, change: impl FnOnce(Hop) -> Hop) -> Servers {
    match (servers, side) {
        (
            Servers::Mail {
                receives,
                incoming,
                outgoing,
            },
            Side::Incoming,
        ) => Servers::Mail {
            receives,
            incoming: change(incoming),
            outgoing,
        },
        (
            Servers::Mail {
                receives,
                incoming,
                outgoing,
            },
            Side::Outgoing,
        ) => Servers::Mail {
            receives,
            incoming,
            outgoing: change(outgoing),
        },
        (jmap @ Servers::Jmap { .. }, _) => jmap,
    }
}

fn endpoint(side: Side, receives: Receives, hop: &Hop) -> Result<Endpoint, Field> {
    let host = hop.host.trim();
    if !names_a_host(host) {
        return Err(Field::Host(side));
    }
    let port = match hop.port.as_deref().map(str::trim) {
        None | Some("") => usual_port(side, receives, hop.security),
        Some(typed) => typed
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| typed.parse().ok())
            .flatten()
            .filter(|port| *port != 0)
            .ok_or(Field::Port(side))?,
    };
    Ok(Endpoint {
        host: host.to_owned(),
        port,
        tls: hop.security.tls(),
    })
}

/// Whether `host` is a name or an IPv4 address and nothing more: no scheme, port or path.
fn names_a_host(host: &str) -> bool {
    host.len() <= 253
        && !host.starts_with(['.', '-'])
        && !host.is_empty()
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// A session's address: https, or http on this computer, where nothing can listen in.
fn session_url(typed: &str) -> Option<String> {
    let url = url::Url::parse(typed.trim()).ok()?;
    let here = match url.host()? {
        url::Host::Domain(name) => name == "localhost",
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    };
    let secret_free = url.username().is_empty() && url.password().is_none();
    let safe = url.scheme() == "https" || (url.scheme() == "http" && here);
    (safe && secret_free).then(|| typed.trim().to_owned())
}

/// The user name typed, when one was.
fn login(typed: &str) -> Result<Option<String>, Field> {
    let typed = typed.trim();
    match typed {
        "" => Ok(None),
        _ if typed.len() <= 256 && !typed.chars().any(char::is_control) => {
            Ok(Some(typed.to_owned()))
        }
        _ => Err(Field::Login),
    }
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
