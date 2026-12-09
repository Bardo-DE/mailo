//! Which servers an address has, decided over what a lookup found: the built-in table, the
//! provider files, and the mapping of a discovery answer onto an account plan. No lookup is made
//! here.
//!
//! What a domain's servers are, and where to look, is `account-discover`'s, and which provider an
//! address belongs to is the accounts service's provider files' (`matching`): [`providers`] ships them. This is
//! the part between the accounts service's answer and the account: [`map`] turns it into mailo's [`Found`] (an
//! account plan and where it came from), and a miss into a typed [`Failed`]. The lookup itself,
//! over `mail-core`'s resolver and HTTP client, is `mail_core::discover`.
//!
//! What lives here, because a provider file or a discovery answer has no place for it: the OAuth
//! preset an issuer's mail servers take ([`mail_domain::presets::preset_for_issuer`], found from
//! the host an answer names), the capabilities expected of a server, the refusal of a personal
//! Microsoft mailbox, and the rule that only implicit TLS is used for a server found by
//! discovery.

pub mod offer;
pub mod providers;

pub use offer::{Looked, settle, typed, typed_domain};

use account_core::{Family, ServiceEndpoint, Tls as Wire};
use account_discover::{Found as Servers, Outcome, ProviderLead, SearchError, Source as Via};
use account_provider::{DomainMatch, DomainName, Issuer, ProviderSpec};
use base_url::UrlScheme;
use jiff::Timestamp;
use mail_domain::presets::{self, Manual, ManualPop3, Preset};
use mail_domain::{AuthPlan, Endpoint, OAuthIssuer, Outgoing, Retry, SaslMech, Tls, Username};
use std::sync::RwLock;

/// Where a configuration came from, which is what the user is asked to trust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A provider file lists the address's domain.
    Provider { label: String },
    /// A provider file claims the domain's mail exchanger.
    ProviderMx {
        label: String,
        /// The MX host that gave it away.
        exchanger: Option<String>,
    },
    /// The domain's own autoconfig document, or the public ISPDB's for it.
    Autoconfig,
    /// RFC 6186 SRV records in the domain's DNS.
    Srv,
    /// The ISPDB's document for the operator of the domain's mail exchanger.
    MxAutoconfig,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::Provider { label } => write!(f, "from the provider list ({label})"),
            Source::ProviderMx {
                label,
                exchanger: Some(exchanger),
            } => write!(
                f,
                "via MX → {label} (mail for the domain goes to {exchanger})"
            ),
            Source::ProviderMx {
                label,
                exchanger: None,
            } => write!(f, "via MX → {label}"),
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
        /// Every step tried and what came of it, as `SearchError` prints them.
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

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::Broken(why) => f.write_str(why),
            Failed::NoServers { address, tried, .. } => {
                write!(f, "could not find servers for {address}: {tried}")
            }
            Failed::Unreachable { address, why, .. } => {
                write!(f, "could not find servers for {address}: {why}")
            }
        }
    }
}

impl std::error::Error for Failed {}

/// Whether a client that signs personal Microsoft accounts in is set up, asked at each address.
type PersonalOpen = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// What the program's edge recorded ([`judge_personal_microsoft_by`]); none, as in every test,
/// refuses a personal address.
static PERSONAL_OPEN: RwLock<Option<PersonalOpen>> = RwLock::new(None);

/// Record how to ask whether a personal Microsoft account (`outlook.com`, `hotmail.com`) can be
/// signed in: it can when the installed clients hold a Microsoft client registered for personal
/// accounts. It is asked at each address, so a client set up while the program runs counts. Until
/// one does, a personal address is told why it is refused.
pub fn judge_personal_microsoft_by(ask: Option<PersonalOpen>) {
    *PERSONAL_OPEN.write().unwrap_or_else(|e| e.into_inner()) = ask;
}

fn personal_microsoft_open() -> bool {
    PERSONAL_OPEN
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|ask| ask())
}

/// What a personal Microsoft mailbox is told: it no longer takes a password, and the client
/// supports work and school Microsoft 365 mailboxes only.
const PERSONAL_MICROSOFT: &str = "this is a personal Microsoft mailbox. Those no longer accept \
    passwords, and recent ones refuse client sending even with OAuth; this client supports work \
    and school Microsoft 365 mailboxes only";

/// The provider whose own domain `address` is at (`gmail.com` is Google's), when a provider file
/// names that domain. A domain no file names, someone's own, is nobody's here: only a lookup
/// finds whose it is. Asks nothing of the network.
pub fn claimed_by(address: &str) -> Option<&'static ProviderSpec> {
    let domain = domain_of(address)?;
    providers::set()
        .claiming(&domain, &[])
        .into_iter()
        .find(|(_, via)| *via == DomainMatch::Domain)
        .map(|(spec, _)| spec)
}

/// The address's domain, when it is one: what follows the last `@` (a quoted local part may
/// contain one), with something before it.
fn domain_of(address: &str) -> Option<DomainName> {
    let (local, domain) = address.rsplit_once('@')?;
    // an address whose domain does not parse has no domain to look up
    (!local.is_empty()).then(|| DomainName::parse(domain).ok())?
}

/// Whether `spec` is Microsoft's and claims `domain` as a personal one (`outlook.com`), not as a
/// tenant's (`contoso.onmicrosoft.com`): the file lists a tenant's as a suffix.
///
/// Basic authentication was retired on personal Outlook.com on 2024-09-16, and recently created
/// personal mailboxes are reported to have SMTP client authentication permanently off, failing
/// even under OAuth. the accounts service's `microsoft.toml` claims both through one multi-tenant client; such
/// an address is set up only where an installed client signs personal accounts in
/// ([`personal_preset`]), and otherwise told why not, rather than configured to fail at sending.
fn personal_microsoft(spec: &ProviderSpec, domain: &DomainName) -> bool {
    spec.auth.issuer == Some(Issuer::Microsoft)
        && !spec
            .matching
            .domain_suffixes
            .iter()
            .any(|suffix| domain.is_within(suffix))
}

/// What `address`'s domain says of a Microsoft account: personal when Microsoft's provider file
/// claims it as one of its own consumer domains (`outlook.com`, `hotmail.com`, `live.com`,
/// `msn.com` and the rest), and an organisation's otherwise.
///
/// Only a guess from a name, so it comes second to the tenant a sign-in names
/// (`presets::microsoft_account`).
pub fn microsoft_domain(address: &str) -> presets::MicrosoftAccount {
    let personal = domain_of(address).is_some_and(|domain| {
        providers::set()
            .claiming(&domain, &[])
            .into_iter()
            .any(|(spec, via)| via == DomainMatch::Domain && personal_microsoft(spec, &domain))
    });
    match personal {
        true => presets::MicrosoftAccount::Personal,
        false => presets::MicrosoftAccount::Organisation,
    }
}

/// The built-in table: what an address alone proves, so that nothing is looked up and nothing
/// need be confirmed.
///
/// A provider file that lists the address's domain and signs in with OAuth gives its issuer's
/// preset: Gmail's (`gmail.com`, `googlemail.com`) and a Microsoft 365 tenant's
/// (`<tenant>.onmicrosoft.com`). A domain that merely has an MX at a provider is not proved by
/// its address and goes through discovery, which shows what it found and asks. Nor does a
/// provider that signs in with a password: its hosts are shown for a yes first. A personal
/// Microsoft domain is not here either: discovery says why, or, where a client signs personal
/// accounts in ([`judge_personal_microsoft_by`]), sets it up as a personal account.
///
/// The address is kept exactly as typed; only the lookup folds case.
pub fn known(address: &str, now: Timestamp) -> Option<Preset> {
    let domain = domain_of(address)?;
    let (spec, via) = providers::set().claiming(&domain, &[]).into_iter().next()?;
    if via != DomainMatch::Domain || personal_microsoft(spec, &domain) {
        return None;
    }
    // An issuer with no mail use offers no mail preset.
    let issuer = crate::issuer_from_service(spec.auth.issuer?).ok()?;
    Some(presets::preset_for_issuer(issuer, address, now))
}

/// A search's answer as an account plan, and where it came from.
///
/// Pure: what the network said is already in `outcome`.
pub fn map(outcome: Outcome, address: &str, now: Timestamp) -> Result<Found, Failed> {
    match outcome {
        Outcome::Provider(lead) => from_provider(&lead, address, now),
        Outcome::Servers(servers) => from_servers(&servers, address, now),
    }
}

/// A provider file that claims the address: its issuer's preset when it signs in with OAuth,
/// otherwise a password plan at the servers the file names.
fn from_provider(lead: &ProviderLead, address: &str, now: Timestamp) -> Result<Found, Failed> {
    let Some(spec) = providers::set().get(&lead.provider) else {
        return Err(no_servers(address, Gap::Nothing, "no such provider"));
    };
    let personal = lead.via == DomainMatch::Domain
        && domain_of(address).is_some_and(|domain| personal_microsoft(spec, &domain));
    let preset = match spec.auth.issuer {
        _ if personal => personal_preset(address, now)?,
        Some(issuer) => {
            let issuer = crate::issuer_from_service(issuer)
                .map_err(|_| no_servers(address, Gap::Nothing, "its mail is not read here"))?;
            presets::preset_for_issuer(issuer, address, now)
        }
        None => from_file(spec, address, now)?,
    };
    let label = spec.label.clone();
    let source = match lead.via {
        DomainMatch::Domain => Source::Provider { label },
        DomainMatch::Mx => Source::ProviderMx {
            label,
            exchanger: lead.exchanger.as_ref().map(ToString::to_string),
        },
    };
    Ok(Found { source, preset })
}

/// A password plan at the IMAP and SMTP servers a provider file names.
///
/// The file is curated, so a submission server that upgrades with STARTTLS (`smtp://`) is used,
/// required, as Microsoft's is; an IMAP server that does so is not, because mailo's IMAP has no
/// STARTTLS.
fn from_file(spec: &ProviderSpec, address: &str, now: Timestamp) -> Result<Preset, Failed> {
    let origin = |family: Family| {
        spec.capabilities
            .iter()
            .find(|row| row.family == family)
            // a row whose endpoint is no URL offers none of that family
            .and_then(|row| account_core::EndpointUrl::parse(row.endpoint.as_deref()?).ok())
            .map(|url| url.origin())
    };
    let (Some(imap), Some(smtp)) = (origin(Family::Imap), origin(Family::Smtp)) else {
        return Err(no_servers(
            address,
            Gap::Nothing,
            "the file names no IMAP and SMTP servers",
        ));
    };
    let smtp_tls = match smtp.scheme {
        UrlScheme::Smtps => Tls::Implicit,
        UrlScheme::Smtp => Tls::StartTlsRequired,
        _ => {
            return Err(no_servers(
                address,
                Gap::Nothing,
                "the file's SMTP server is not SMTP",
            ));
        }
    };
    if imap.scheme != UrlScheme::Imaps {
        return Err(no_servers(
            address,
            Gap::StartTlsOnly,
            &format!(
                "the file's IMAP server is {}:{} without TLS from the first byte",
                imap.host, imap.port
            ),
        ));
    }
    let mut preset = presets::manual(
        address,
        &Manual {
            imap: mail_domain::Endpoint {
                host: imap.host,
                port: imap.port,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: smtp.host,
                port: smtp.port,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        },
        now,
    );
    if let Outgoing::Smtp(Endpoint { tls, .. }) = &mut preset.plan.outgoing {
        *tls = smtp_tls;
    }
    Ok(preset)
}

/// Servers a source named. Implicit TLS only: an upgrade is strippable, and a cleartext password
/// is a cleartext password. A server that does not offer it is declined, and the result says that
/// is what happened, so the user can configure the account by hand.
///
/// OAuth comes first, as it did: where the document names an issuer mailo reads mail through
/// (`issuer_named`) or one of its OAuth2 servers is such an issuer's host (`issuer_for_server`),
/// the issuer's own preset is used whole, because its scopes and capabilities were measured and a
/// document's were not. Otherwise the account signs in with a password, on the IMAP server, or
/// on the first POP3 server when the document names no IMAP one.
fn from_servers(servers: &Servers, address: &str, now: Timestamp) -> Result<Found, Failed> {
    let source = match servers.source {
        Via::Srv => Source::Srv,
        Via::Mx => Source::MxAutoconfig,
        // `discover_mail` returns the others as `Outcome::Provider` or never.
        _ => Source::Autoconfig,
    };
    if let Some(issuer) = oauth_issuer(servers) {
        let preset = presets::preset_for_issuer(issuer, address, now);
        return Ok(Found {
            source,
            preset: guard(address, preset, now)?,
        });
    }
    let by = |family: Family| servers.endpoints.iter().find(|e| e.family == family);
    let Some(smtp) = by(Family::Smtp) else {
        return Err(no_servers(
            address,
            Gap::Nothing,
            "no IMAP and SMTP servers are named",
        ));
    };
    let smtp_origin = smtp.url.origin();
    let (mut preset, login) = match (by(Family::Imap), servers.pop3.first()) {
        (Some(imap), _) => {
            if [imap, smtp].iter().any(|e| e.tls != Wire::Implicit) {
                let offered = [imap, smtp].map(offer).join(", ");
                return Err(no_servers(
                    address,
                    Gap::StartTlsOnly,
                    &format!("the servers offered use only STARTTLS or no TLS: {offered}"),
                ));
            }
            let incoming = imap.url.origin();
            let preset = presets::manual(
                address,
                &Manual {
                    imap: mail_domain::Endpoint {
                        host: incoming.host,
                        port: incoming.port,
                        tls: mail_domain::Tls::Implicit,
                    },
                    smtp: mail_domain::Endpoint {
                        host: smtp_origin.host,
                        port: smtp_origin.port,
                        tls: mail_domain::Tls::Implicit,
                    },
                    login: None,
                },
                now,
            );
            (preset, &imap.login.0)
        }
        (None, Some(pop3)) => {
            if pop3.tls != Wire::Implicit || smtp.tls != Wire::Implicit {
                let offered = format!(
                    "POP3 {}:{} ({}), {}",
                    pop3.host,
                    pop3.port,
                    socket_said(pop3.tls),
                    offer(smtp)
                );
                return Err(no_servers(
                    address,
                    Gap::StartTlsOnly,
                    &format!("the servers offered use only STARTTLS or no TLS: {offered}"),
                ));
            }
            let preset = presets::manual_pop3(
                address,
                &ManualPop3 {
                    pop3: mail_domain::Endpoint {
                        host: pop3.host.clone(),
                        port: pop3.port,
                        tls: mail_domain::Tls::Implicit,
                    },
                    smtp: mail_domain::Endpoint {
                        host: smtp_origin.host,
                        port: smtp_origin.port,
                        tls: mail_domain::Tls::Implicit,
                    },
                    login: None,
                },
            );
            (preset, &pop3.login.0)
        }
        (None, None) => {
            return Err(no_servers(
                address,
                Gap::Nothing,
                "no IMAP and SMTP servers are named",
            ));
        }
    };
    // One login for both directions, which is what `AuthPlan` holds: the incoming server's,
    // since that is the one used first and the one a wrong name shows up on.
    preset.plan.auth = AuthPlan::Password {
        username: username(login, address),
        sasl: vec![SaslMech::Plain],
    };
    Ok(Found { source, preset })
}

/// The issuer a document's OAuth2 offer leads to: the one its `<oAuth2><issuer>` names, else the
/// one whose tokens an OAuth2 server's host takes. `None` for a document that offers none, or
/// only on somebody else's servers.
pub fn oauth_issuer(servers: &Servers) -> Option<OAuthIssuer> {
    let offer = servers.oauth.as_ref()?;
    offer
        .issuer
        .as_deref()
        .and_then(presets::issuer_named)
        .or_else(|| {
            offer
                .servers
                .iter()
                .find_map(|server| presets::issuer_for_server(&server.host))
        })
}

/// Refuse the managed-tenant preset for a personal Microsoft address, however it was reached,
/// unless a client signs personal accounts in: then the personal preset takes its place.
fn guard(address: &str, preset: Preset, now: Timestamp) -> Result<Preset, Failed> {
    let tenant = matches!(
        preset.plan.auth,
        AuthPlan::OAuth {
            issuer: mail_domain::OAuthIssuer::Microsoft,
            ..
        }
    );
    let personal = microsoft_domain(address) == presets::MicrosoftAccount::Personal;
    if tenant && personal {
        personal_preset(address, now)
    } else {
        Ok(preset)
    }
}

/// The personal Microsoft preset for `address`, or why there is none: no installed client signs
/// personal accounts in.
fn personal_preset(address: &str, now: Timestamp) -> Result<Preset, Failed> {
    if personal_microsoft_open() {
        Ok(presets::microsoft_for(
            presets::MicrosoftAccount::Personal,
            address,
            now,
        ))
    } else {
        Err(personal_refusal(address))
    }
}

fn personal_refusal(address: &str) -> Failed {
    no_servers(address, Gap::PersonalMicrosoft, PERSONAL_MICROSOFT)
}

/// A server declined, as the user is shown it: `IMAP host:port (STARTTLS)`.
fn offer(endpoint: &ServiceEndpoint) -> String {
    let origin = endpoint.url.origin();
    let protocol = match endpoint.family {
        Family::Imap => "IMAP",
        Family::Smtp => "SMTP",
        _ => "server",
    };
    format!(
        "{protocol} {}:{} ({})",
        origin.host,
        origin.port,
        socket_said(endpoint.tls)
    )
}

fn socket_said(tls: Wire) -> &'static str {
    match tls {
        Wire::Implicit => "SSL",
        Wire::StartTls => "STARTTLS",
        Wire::Plain => "no TLS",
    }
}

/// A login as a [`Username`]: the whole address, the part before the `@`, or a name of its own.
fn username(login: &str, address: &str) -> Username {
    let login = login.trim();
    let local = address.rsplit_once('@').map_or(address, |(local, _)| local);
    if login.is_empty() || login.eq_ignore_ascii_case(address) {
        Username::SameAsAddress
    } else if login == local {
        Username::LocalPart
    } else {
        Username::Literal(login.to_owned())
    }
}

fn no_servers(address: &str, gap: Gap, tried: &str) -> Failed {
    Failed::NoServers {
        address: address.to_owned(),
        gap,
        tried: tried.to_owned(),
    }
}

/// What a search that found nothing means for `address`.
pub fn classify(address: &str, why: &SearchError) -> Failed {
    if why.offline() {
        return Failed::Unreachable {
            address: address.to_owned(),
            retry: Retry::Now,
            why: why.to_string(),
        };
    }
    no_servers(address, Gap::Nothing, &why.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use account_core::{EndpointUrl, LoginName};
    use account_discover::{Miss, SearchOptions, Tried, parse_autoconfig, parse_autoconfig_with};
    use mail_domain::Incoming;

    fn now() -> Timestamp {
        "2026-09-24T12:00:00Z".parse().unwrap()
    }

    fn document(servers: &str) -> String {
        format!(
            r#"<?xml version="1.0"?>
    <clientConfig version="1.1"><emailProvider id="example.test">{servers}</emailProvider></clientConfig>"#
        )
    }

    fn server(
        side: &str,
        kind: &str,
        (host, port, socket): (&str, u16, &str),
        user: &str,
        auth: &[&str],
    ) -> String {
        let auth: String = auth
            .iter()
            .map(|a| format!("<authentication>{a}</authentication>"))
            .collect();
        format!(
            "<{side}Server type=\"{kind}\"><hostname>{host}</hostname><port>{port}</port>\
             <socketType>{socket}</socketType><username>{user}</username>{auth}</{side}Server>"
        )
    }

    fn imap_smtp(
        imap: (&str, u16, &str),
        smtp: (&str, u16, &str),
        user: &str,
        auth: &[&str],
    ) -> String {
        document(&format!(
            "{}{}",
            server("incoming", "imap", imap, user, auth),
            server("outgoing", "smtp", smtp, user, auth)
        ))
    }

    fn imap_host(found: &Found) -> &str {
        match &found.preset.plan.incoming {
            Incoming::Imap(Endpoint { host, .. }) => host,
            other => panic!("{other:?}"),
        }
    }

    fn found_in(xml: &str, address: &str) -> Result<Found, Failed> {
        let servers = parse_autoconfig(xml, address).expect("a readable document");
        map(Outcome::Servers(servers), address, now())
    }

    /// A document read under the options mailo's search uses (`run`), then mapped.
    fn found_under_mailo(xml: &str, address: &str) -> Result<Found, Failed> {
        let options = SearchOptions {
            starttls_only: true,
            report_pop3: true,
            oauth_only_ok: true,
        };
        let servers = parse_autoconfig_with(xml, address, &options).expect("a usable document");
        map(Outcome::Servers(servers), address, now())
    }

    fn endpoint(family: Family, url: &str, tls: Wire, login: &str) -> ServiceEndpoint {
        ServiceEndpoint {
            family,
            url: EndpointUrl::parse(url).unwrap(),
            tls,
            login: LoginName(login.to_owned()),
        }
    }

    // ---- the built-in table ---------------------------------------------------------------------

    /// What an address alone proves, and no more: Gmail's domains and a Microsoft 365 tenant's
    /// fallback domain. The preset keeps the address as typed.
    #[test]
    fn the_built_in_table_is_what_the_address_alone_proves() {
        for (address, issuer) in [
            ("someone@gmail.com", OAuthIssuer::Google),
            ("someone@GMAIL.com", OAuthIssuer::Google),
            ("someone@googlemail.com", OAuthIssuer::Google),
            ("Someone@GoogleMail.COM", OAuthIssuer::Google),
            ("me@onmicrosoft.com", OAuthIssuer::Microsoft),
            ("me@contoso.onmicrosoft.com", OAuthIssuer::Microsoft),
            // A quoted local part may contain an `@`; the domain is what follows the last one.
            ("\"odd@name\"@gmail.com", OAuthIssuer::Google),
        ] {
            let preset = known(address, now()).unwrap_or_else(|| panic!("{address}"));
            assert!(
                matches!(preset.plan.auth, AuthPlan::OAuth { issuer: got, .. } if got == issuer),
                "{address}: {:?}",
                preset.plan.auth
            );
            assert_eq!(preset.plan.address, address);
            // A tenant's account reads through Graph, whose capabilities are asked for before
            // the first fetch; Gmail's preset starts from what it expects.
            match issuer {
                OAuthIssuer::Microsoft => {
                    assert_eq!(preset.plan.incoming, Incoming::Graph, "{address}");
                }
                _ => assert_eq!(preset.expected_caps.observed_at, now(), "{address}"),
            }
        }
    }

    #[test]
    fn the_built_in_table_leaves_the_rest_to_discovery() {
        for address in [
            "someone@example.com",
            "someone@sub.gmail.com",
            "someone@gmail.com.evil.test",
            "me@notonmicrosoft.com",
            "me@onmicrosoft.com.evil.test",
            // A domain with an MX at a provider is not proved by its address.
            "me@firm.example",
            // A provider that signs in with a password shows its hosts for a yes first.
            "me@fastmail.com",
            "me@icloud.com",
            // A personal Microsoft mailbox is refused, with the reason, by discovery.
            "me@outlook.com",
            "me@Hotmail.com",
            "not-an-address",
            "",
            "@gmail.com",
            "someone@",
            "@",
        ] {
            assert_eq!(known(address, now()), None, "{address:?}");
        }
    }

    // ---- provider files ---------------------------------------------------------------------------

    // ---- servers a document or DNS named ---------------------------------------------------------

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

    /// OAuth is taken where the server's host is an issuer's, the issuer's own preset used whole,
    /// and not for a lookalike.
    #[test]
    fn a_server_at_an_issuers_host_signs_in_with_that_issuer() {
        let both = ["OAuth2", "password-cleartext"];
        let google = found_in(
            &imap_smtp(
                ("imap.gmail.com", 993, "SSL"),
                ("smtp.gmail.com", 465, "SSL"),
                "%EMAILADDRESS%",
                &both,
            ),
            "me@firm.example",
        )
        .expect("google");
        assert!(matches!(
            google.preset.plan.auth,
            AuthPlan::OAuth {
                issuer: mail_domain::OAuthIssuer::Google,
                ..
            }
        ));
        // Microsoft's document offers submission with STARTTLS, which a found server may not use,
        // but OAuth is taken first and the issuer's preset used whole.
        let microsoft = found_in(
            &imap_smtp(
                ("outlook.office365.com", 993, "SSL"),
                ("smtp.office365.com", 587, "STARTTLS"),
                "%EMAILADDRESS%",
                &both,
            ),
            "me@firm.example",
        )
        .expect("microsoft");
        assert!(matches!(
            microsoft.preset.plan.auth,
            AuthPlan::OAuth {
                issuer: mail_domain::OAuthIssuer::Microsoft,
                ..
            }
        ));
        let lookalike = found_in(
            &imap_smtp(
                ("imap.evil-gmail.com", 993, "SSL"),
                ("smtp.evil-gmail.com", 465, "SSL"),
                "%EMAILADDRESS%",
                &both,
            ),
            "me@firm.example",
        )
        .expect("lookalike");
        assert!(matches!(
            lookalike.preset.plan.auth,
            AuthPlan::Password { .. }
        ));
    }

    #[test]
    fn a_starttls_only_domain_is_named_a_starttls_gap() {
        let xml = imap_smtp(
            ("imap.example.test", 143, "STARTTLS"),
            ("smtp.example.test", 587, "STARTTLS"),
            "%EMAILADDRESS%",
            &["password-cleartext"],
        );
        let failed = found_in(&xml, "me@example.test").unwrap_err();
        assert!(matches!(
            failed,
            Failed::NoServers {
                gap: Gap::StartTlsOnly,
                ..
            }
        ));
        let said = failed.to_string();
        assert!(said.contains("STARTTLS"), "{said}");
        assert!(said.contains("imap.example.test:143"), "{said}");
    }

    #[test]
    fn servers_found_by_dns_are_named_for_the_confirmation() {
        let servers = Servers {
            endpoints: vec![
                endpoint(
                    Family::Imap,
                    "imaps://mail.example.test:993",
                    Wire::Implicit,
                    "me@example.test",
                ),
                endpoint(
                    Family::Smtp,
                    "smtps://mail.example.test:465",
                    Wire::Implicit,
                    "me@example.test",
                ),
            ],
            claims: Vec::new(),
            source: Via::Srv,
            oauth: None,
            pop3: Vec::new(),
        };
        let found = map(Outcome::Servers(servers), "me@example.test", now()).expect("found");
        assert_eq!(found.source, Source::Srv);
        assert_eq!(found.source.to_string(), "from DNS SRV");
        assert_eq!(imap_host(&found), "mail.example.test");
    }

    #[test]
    fn every_source_names_itself_the_way_the_confirmation_prints_it() {
        for (source, want) in [
            (Source::Autoconfig, "from autoconfig"),
            (Source::Srv, "from DNS SRV"),
            (Source::MxAutoconfig, "via MX, from the Thunderbird ISPDB"),
            (
                Source::Provider {
                    label: "Fastmail".to_owned(),
                },
                "from the provider list (Fastmail)",
            ),
            (
                Source::ProviderMx {
                    label: "Google".to_owned(),
                    exchanger: None,
                },
                "via MX → Google",
            ),
        ] {
            assert_eq!(source.to_string(), want);
        }
    }

    // ---- mailo's own selection rules over the account-discover seams -----------------------------
    //
    // OAuth2 and issuers, POP3 only as a last resort, and STARTTLS-only documents as misses.

    const ADDRESS: &str = "someone@example.test";

    /// An old-style document: servers inside one provider, optionally with an `<oAuth2>` issuer.
    fn doc_with_issuer(servers: String, issuer: Option<&str>) -> String {
        let xml = document(&servers);
        match issuer {
            Some(issuer) => xml.replace(
                "</clientConfig>",
                &format!("<oAuth2><issuer>{issuer}</issuer></oAuth2></clientConfig>"),
            ),
            None => xml,
        }
    }

    /// An issuer the document names, or an OAuth2 server at an issuer's host, gives
    /// that issuer's preset whole.
    #[test]
    fn oauth2_through_a_known_issuer_uses_that_providers_preset() {
        let named = doc_with_issuer(
            [
                server(
                    "incoming",
                    "imap",
                    ("imap.example.test", 993, "SSL"),
                    "",
                    &["OAuth2"],
                ),
                server(
                    "outgoing",
                    "smtp",
                    ("smtp.example.test", 465, "SSL"),
                    "",
                    &["OAuth2"],
                ),
            ]
            .concat(),
            Some("login.microsoftonline.com"),
        );
        let found = found_under_mailo(&named, ADDRESS).expect("named");
        assert!(matches!(
            found.preset.plan.auth,
            AuthPlan::OAuth {
                issuer: mail_domain::OAuthIssuer::Microsoft,
                ..
            }
        ));
        // No issuer element, but the server is one whose tokens come from a known issuer.
        let both = ["OAuth2", "password-cleartext"];
        let implied = imap_smtp(
            ("imap.gmail.com", 993, "SSL"),
            ("smtp.gmail.com", 465, "SSL"),
            "",
            &both,
        );
        let found = found_under_mailo(&implied, ADDRESS).expect("implied");
        assert!(matches!(
            found.preset.plan.auth,
            AuthPlan::OAuth {
                issuer: mail_domain::OAuthIssuer::Google,
                ..
            }
        ));
        assert_eq!(found.preset.plan.address, ADDRESS);
    }

    /// OAuth2 through an issuer nobody here reads mail through, with a password also
    /// offered, is a password plan.
    #[test]
    fn oauth2_through_an_unknown_issuer_falls_back_to_a_password() {
        let both = ["OAuth2", "password-cleartext"];
        let xml = doc_with_issuer(
            [
                server(
                    "incoming",
                    "imap",
                    ("imap.example.test", 993, "SSL"),
                    "",
                    &both,
                ),
                server(
                    "outgoing",
                    "smtp",
                    ("smtp.example.test", 465, "SSL"),
                    "",
                    &both,
                ),
            ]
            .concat(),
            Some("auth.example.test"),
        );
        let found = found_under_mailo(&xml, ADDRESS).expect("password");
        assert!(matches!(found.preset.plan.auth, AuthPlan::Password { .. }));
        assert_eq!(imap_host(&found), "imap.example.test");
    }

    #[test]
    fn a_personal_microsoft_address_is_not_given_the_tenant_preset() {
        let xml = imap_smtp(
            ("outlook.office365.com", 993, "SSL"),
            ("smtp.office365.com", 465, "SSL"),
            "",
            &["OAuth2"],
        );
        let failed = found_under_mailo(&xml, "someone@hotmail.com").unwrap_err();
        assert!(
            matches!(
                failed,
                Failed::NoServers {
                    gap: Gap::PersonalMicrosoft,
                    ..
                }
            ),
            "{failed:?}"
        );
        assert!(found_under_mailo(&xml, "me@firm.example").is_ok());
    }

    /// POP3 serves only when no IMAP server will do, with its own login.
    #[test]
    fn pop3_is_used_only_when_no_imap_server_will_do() {
        let pop3_first = document(
            &[
                server(
                    "incoming",
                    "pop3",
                    ("pop.example.test", 995, "SSL"),
                    "%EMAILLOCALPART%",
                    &["password-cleartext"],
                ),
                server(
                    "incoming",
                    "imap",
                    ("imap.example.test", 143, "STARTTLS"),
                    "",
                    &[],
                ),
                server(
                    "outgoing",
                    "smtp",
                    ("smtp.example.test", 465, "SSL"),
                    "",
                    &[],
                ),
            ]
            .concat(),
        );
        let found = found_under_mailo(&pop3_first, ADDRESS).expect("pop3");
        assert!(matches!(
            found.preset.plan.incoming,
            Incoming::Pop3 { endpoint: Endpoint { ref host, port: 995, tls: Tls::Implicit }, .. } if host == "pop.example.test"
        ));
        assert!(matches!(
            found.preset.plan.auth,
            AuthPlan::Password {
                username: Username::LocalPart,
                ..
            }
        ));
        assert!(matches!(
            found.preset.plan.outgoing,
            Outgoing::Smtp(Endpoint { ref host, port: 465, .. }) if host == "smtp.example.test"
        ));

        // An IMAP server that will do wins over a POP3 one listed before it.
        let both = document(
            &[
                server(
                    "incoming",
                    "pop3",
                    ("pop.example.test", 995, "SSL"),
                    "",
                    &[],
                ),
                server(
                    "incoming",
                    "imap",
                    ("imap.example.test", 993, "SSL"),
                    "",
                    &[],
                ),
                server(
                    "outgoing",
                    "smtp",
                    ("smtp.example.test", 465, "SSL"),
                    "",
                    &[],
                ),
            ]
            .concat(),
        );
        let found = found_under_mailo(&both, ADDRESS).expect("imap");
        assert_eq!(imap_host(&found), "imap.example.test");
    }

    // ---- a miss ----------------------------------------------------------------------------------

    #[test]
    fn a_miss_is_typed_and_says_what_the_search_found() {
        let tried = |miss| Tried {
            what: "https://example.test/".to_owned(),
            miss,
        };
        let offline = SearchError {
            tried: vec![tried(Miss::Unreachable)],
        };
        assert!(matches!(
            classify("me@example.test", &offline),
            Failed::Unreachable {
                retry: Retry::Now,
                ..
            }
        ));
        let nothing = SearchError {
            tried: vec![tried(Miss::Absent)],
        };
        let failed = classify("me@example.test", &nothing);
        assert!(matches!(
            failed,
            Failed::NoServers {
                gap: Gap::Nothing,
                ..
            }
        ));
        assert_eq!(
            failed.to_string(),
            format!("could not find servers for me@example.test: {nothing}")
        );
    }
}
