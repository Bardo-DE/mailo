//! What mailo knows about mail providers, as data.
//!
//! The facts are `providers.toml`, embedded and parsed once: a provider's domains and servers, the
//! OAuth scopes and issuers it signs in with, the Graph API, how its servers word a refusal, and
//! which brand names its domains stand behind. This module is the typed reader; no other code in
//! the program spells those facts out. A test reads every entry back and checks it is consistent.
//!
//! Domains are compared whole, by label: `imap.gmail.com` is under `gmail.com`, `evil-gmail.com`
//! and `gmail.com.evil.test` are not. Getting that wrong only produces a misleading warning here,
//! but the same mistake in a security decision is how the wrong host gets trusted.

use crate::account::{Endpoint, OAuthIssuer};
use crate::state::MailboxRole;
use serde::Deserialize;
use std::sync::OnceLock;

mod added;
pub use added::{BadProviders, Providers, Refused};

const TEXT: &str = include_str!("../providers.toml");

/// What a provider goes by in the table and its icon cache: `google`, `microsoft`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(transparent)]
pub struct ProviderId(String);

impl ProviderId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ProviderId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A mail provider.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub id: ProviderId,
    /// What a window calls the service an account is on.
    pub name: String,
    /// What the add-account list calls it, when that is not `name`.
    #[serde(default)]
    label: Option<String>,
    /// The short name beside a row.
    pub short: String,
    /// Whether the add-account list shows it; the file's order is the list's.
    #[serde(default)]
    pub offered: bool,
    /// The authorization server its mail is read through, when it has one.
    #[serde(default)]
    pub issuer: Option<OAuthIssuer>,
    /// The hosts its authorization server answers at (an autoconfig document names one).
    #[serde(default)]
    pub issuer_hosts: Vec<String>,
    /// The domains its servers lie under.
    #[serde(default)]
    pub domains: Vec<String>,
    /// The domains its own addresses are at, whole: `hotmail.com`.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// Domains whose every subdomain is an organisation's at this provider: `onmicrosoft.com`.
    #[serde(default)]
    pub tenants: Vec<String>,
    /// What the mail exchanger of a domain hosted here lies under.
    #[serde(default)]
    pub exchangers: Vec<String>,
    /// Other domains the receiving servers sign `Authentication-Results` as.
    #[serde(default)]
    pub also_signs_as: Vec<String>,
    /// The OAuth scopes a mail sign-in asks for.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// What a password does at its servers.
    #[serde(default)]
    pub passwords: Passwords,
    /// Whether its submission servers file a copy of what they accept in the sender's Sent folder.
    #[serde(default)]
    pub files_sent: bool,
    /// Where its icon is fetched from: https, and the one address a window may fetch.
    #[serde(default)]
    pub icon: Option<String>,
    /// The simultaneous IMAP connections it tolerates.
    #[serde(default)]
    pub max_connections: Option<u8>,
    /// The one of `scopes` that asks for sending over SMTP, which sending through an API replaces.
    #[serde(default)]
    pub smtp_scope: Option<String>,
    /// The `tid` every personal account carries.
    #[serde(default)]
    pub consumer_tenant: Option<String>,
    /// Its IMAP server.
    #[serde(default)]
    pub imap: Option<Endpoint>,
    /// Its SMTP submission server.
    #[serde(default)]
    pub smtp: Option<Endpoint>,
    /// The special-use folders to start from, before `LIST (SPECIAL-USE)` answers.
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// The folder archiving moves to over IMAP, when it has one by name.
    #[serde(default)]
    pub archive_folder: Option<String>,
    /// Where its contacts are read, when they can be.
    #[serde(default)]
    pub contacts: Option<Contacts>,
    /// Its Graph API.
    #[serde(default)]
    pub graph: Option<Graph>,
    /// Its authorization server.
    #[serde(default)]
    pub oauth: Option<OAuth>,
}

/// An authorization server: its pages, and what its sign-in page is asked beyond the standard.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuth {
    /// The page a person signs in on.
    pub authorize: String,
    /// Where a code or a refresh token is exchanged.
    pub token: String,
    /// Names and values added to the sign-in page's query.
    #[serde(default)]
    pub parameters: Vec<(String, String)>,
    /// Where an access token reads whose account it is (OpenID Connect's userinfo). Microsoft has
    /// none here: its mail token is not for it, and Graph is asked instead.
    #[serde(default)]
    pub userinfo: Option<String>,
    /// Its pages for a program registered for every kind of account, where those are others.
    #[serde(default)]
    pub everyone: Option<Pages>,
    /// The program a person registered there, for a provider they added. The built-in ones' are
    /// this installation's configuration and never in the table.
    #[serde(skip)]
    pub client: Option<Registered>,
}

impl OAuth {
    /// The hosts its addresses are at.
    fn hosts(&self) -> impl Iterator<Item = &str> {
        [&self.authorize, &self.token]
            .into_iter()
            .chain(&self.userinfo)
            .filter_map(|address| address.strip_prefix("https://")?.split('/').next())
    }
}

/// An authorization server's two pages.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pages {
    /// The page a person signs in on.
    pub authorize: String,
    /// Where a code or a refresh token is exchanged.
    pub token: String,
}

/// A program registered at an authorization server.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Registered {
    pub id: String,
    /// What some servers issue with every installed program.
    pub secret: Option<String>,
}

impl std::fmt::Debug for Registered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registered")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// How a person signs an account in at a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    /// On the issuer's page, in the browser.
    Browser(OAuthIssuer),
    /// With a password made for this program alone.
    AppPassword,
    /// With the account's password.
    Password,
}

/// Whose an address at one of a provider's own domains is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// A person's, at a domain the provider gives everyone.
    Own,
    /// An organisation's that is the provider's customer.
    Tenant,
}

impl Provider {
    /// What the add-account list calls it.
    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }

    pub fn sign_in(&self) -> SignIn {
        match (self.issuer.clone(), self.passwords) {
            (Some(issuer), _) => SignIn::Browser(issuer),
            (None, Passwords::AppOnly) => SignIn::AppPassword,
            (None, Passwords::Accepted | Passwords::Refused) => SignIn::Password,
        }
    }

    /// Whether addresses at `domain`, in lower case, are the provider's, and whose they are.
    pub fn claims(&self, domain: &str) -> Option<Claim> {
        if self.tenants.iter().any(|tenants| under(domain, tenants)) {
            Some(Claim::Tenant)
        } else {
            self.addresses
                .iter()
                .any(|own| own == domain)
                .then_some(Claim::Own)
        }
    }

    /// Whether `host`, in lower case, is one of the provider's servers' domains or lies under one.
    pub fn serves_at(&self, host: &str) -> bool {
        self.domains.iter().any(|theirs| under(host, theirs))
    }

    /// Whether a mail exchanger at `host`, in lower case, is one of the provider's.
    pub fn receives_at(&self, host: &str) -> bool {
        self.exchangers.iter().any(|theirs| under(host, theirs))
    }
}

/// What a password does at a provider's servers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Passwords {
    /// Accepted, so nothing is said.
    #[default]
    Accepted,
    /// The account password is refused, but an App Password works.
    AppOnly,
    /// Password authentication is switched off; the mailbox needs OAuth.
    Refused,
}

/// A provider's contacts, read with the account's sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contacts {
    /// The OAuth scope reading them needs beyond a mail sign-in's.
    pub scope: String,
    /// The CardDAV address to start from. `None` where they are read through the provider's own
    /// API (Microsoft Graph).
    #[serde(default)]
    pub carddav: Option<String>,
}

/// A folder path and the role it plays.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub path: String,
    pub role: MailboxRole,
}

/// Microsoft Graph: its host and the permissions a mail account asks for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawGraph")]
pub struct Graph {
    /// `graph.microsoft.com`, as a scope's resource names it.
    pub host: String,
    /// `https://graph.microsoft.com`: what its permissions' names start with.
    pub origin: String,
    /// The v1.0 API root, which every request path is joined to.
    pub root: String,
    /// `/me` under the root: who an access token for Graph is for.
    pub me: String,
    /// The permission that says whose account a token is for.
    pub profile_scope: String,
    /// The permission `sendMail` needs.
    pub send_scope: String,
    /// The permission a message over the 4 MB request limit needs beside the send one.
    pub write_scope: String,
    /// The permission the mailbox's automatic replies need.
    pub settings_scope: String,
    /// What an account that reads and sends through Graph signs in for: every permission, then
    /// the one that returns a refresh token.
    pub scopes: Vec<String>,
    /// Graph's well-known name for the archive folder.
    pub archive_folder: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGraph {
    host: String,
    version: String,
    scopes: Vec<String>,
    refresh_scope: String,
    profile: String,
    send: String,
    write: String,
    settings: String,
    archive_folder: String,
}

impl TryFrom<RawGraph> for Graph {
    type Error = String;

    fn try_from(raw: RawGraph) -> Result<Self, String> {
        let origin = format!("https://{}", raw.host);
        let root = format!("{origin}/{}", raw.version);
        let scope = |name: &str| -> Result<String, String> {
            if raw.scopes.iter().any(|s| s == name) {
                Ok(format!("{origin}/{name}"))
            } else {
                Err(format!("graph scope {name:?} is not among its scopes"))
            }
        };
        let mut scopes = raw
            .scopes
            .iter()
            .map(|name| format!("{origin}/{name}"))
            .collect::<Vec<_>>();
        scopes.push(raw.refresh_scope.clone());
        Ok(Graph {
            me: format!("{root}/me"),
            profile_scope: scope(&raw.profile)?,
            send_scope: scope(&raw.send)?,
            write_scope: scope(&raw.write)?,
            settings_scope: scope(&raw.settings)?,
            host: raw.host,
            origin,
            root,
            scopes,
            archive_folder: raw.archive_folder,
        })
    }
}

/// How a server words a refusal that means something specific, by a published code or phrase.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    /// What the refusal means, named as the diagnosis names it (`tenant_smtp_auth_off`).
    pub cause: String,
    /// An enhanced status code (RFC 3463), matched as a whole code.
    #[serde(default)]
    pub code: Option<String>,
    /// A phrase, in upper case, found anywhere in the reply upper-cased.
    #[serde(default)]
    pub text: Option<String>,
}

impl Refusal {
    /// Whether `reply`, a server's words, is this refusal: every part the entry names is there.
    pub fn matches(&self, reply: &str) -> bool {
        let upper = reply.to_uppercase();
        self.code
            .as_deref()
            .is_none_or(|code| has_code(&upper, code))
            && self.text.as_deref().is_none_or(|text| upper.contains(text))
    }
}

/// Whether `text` contains `code` as a whole enhanced status code.
///
/// `contains` reads `5.7.1399` as `5.7.139`. A code is bounded by anything that is not a digit or
/// a dot, which is how every provider writes them: `535 5.7.139 Authentication unsuccessful`.
fn has_code(text: &str, code: &str) -> bool {
    let bounded = |c: Option<char>| !c.is_some_and(|c| c.is_ascii_digit() || c == '.');
    let mut from = 0;
    while let Some(at) = text[from..].find(code) {
        let start = from + at;
        let end = start + code.len();
        if bounded(text[..start].chars().next_back()) && bounded(text[end..].chars().next()) {
            return true;
        }
        from = start + 1;
    }
    false
}

/// A name phishing borrows, and the registered domains that really are theirs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brand {
    /// The word of a display name that names it, lower case: `google`.
    pub word: String,
    /// The brand as it is written: `Google`.
    pub name: String,
    /// The registered domains that are really theirs.
    pub domains: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBrand {
    word: String,
    name: String,
    #[serde(default)]
    providers: Vec<String>,
    #[serde(default)]
    domains: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    provider: Vec<Provider>,
    #[serde(default)]
    refusal: Vec<Refusal>,
    #[serde(default)]
    brand: Vec<RawBrand>,
}

struct Table {
    providers: Vec<Provider>,
    refusals: Vec<Refusal>,
    brands: Vec<Brand>,
}

/// The table, parsed on first use. The file is compiled in and a test parses it, so a failure
/// here is a bug in the file that no build ships.
fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let file: File = toml::from_str(TEXT).expect("providers.toml parses");
        let brands = file
            .brand
            .into_iter()
            .map(|raw| {
                let mut domains = raw.domains;
                for id in &raw.providers {
                    let provider = file
                        .provider
                        .iter()
                        .find(|p| p.id.as_str() == id)
                        .expect("a brand names a provider that is in the file");
                    domains.extend(provider.domains.iter().cloned());
                }
                Brand {
                    word: raw.word,
                    name: raw.name,
                    domains,
                }
            })
            .collect();
        Table {
            providers: file.provider,
            refusals: file.refusal,
            brands,
        }
    })
}

/// Every provider, in the file's order.
pub fn all() -> &'static [Provider] {
    &table().providers
}

/// The provider with this id.
pub fn by_id(id: &str) -> Option<&'static Provider> {
    all().iter().find(|provider| provider.id.as_str() == id)
}

/// The provider whose domains `host` is, or lies under. Case and a trailing dot do not matter.
pub fn by_host(host: &str) -> Option<&'static Provider> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    all()
        .iter()
        .find(|provider| provider.domains.iter().any(|domain| under(&host, domain)))
}

/// The provider whose own domain an address at `domain` is at, and whose the address is. A domain
/// no provider lists, someone's own, is nobody's here: only a lookup finds who hosts it.
pub fn claiming(domain: &str) -> Option<(&'static Provider, Claim)> {
    let domain = domain.to_ascii_lowercase();
    all()
        .iter()
        .find_map(|provider| Some((provider, provider.claims(&domain)?)))
}

/// The provider whose authorization server answers at `host`.
pub fn by_issuer_host(host: &str) -> Option<&'static Provider> {
    let host = host.trim().to_ascii_lowercase();
    all()
        .iter()
        .find(|provider| provider.issuer_hosts.contains(&host))
}

/// The provider in the table that reads its mail through `issuer`; none for one a person added.
pub fn by_issuer(issuer: &OAuthIssuer) -> Option<&'static Provider> {
    all()
        .iter()
        .find(|provider| provider.issuer.as_ref() == Some(issuer))
}

/// Google's entry.
pub fn google() -> &'static Provider {
    by_issuer(&OAuthIssuer::Google).expect("providers.toml has Google")
}

/// Microsoft's entry.
pub fn microsoft() -> &'static Provider {
    by_issuer(&OAuthIssuer::Microsoft).expect("providers.toml has Microsoft")
}

/// What a person knows `issuer` as: its provider's label, or the name an added one was given.
pub fn issuer_label(issuer: &OAuthIssuer) -> &str {
    by_issuer(issuer).map_or(issuer.as_str(), Provider::label)
}

/// The providers the add-account list shows, in its order.
pub fn offered() -> impl Iterator<Item = &'static Provider> {
    all().iter().filter(|provider| provider.offered)
}

/// How providers word the refusals worth explaining, in the order they are tried.
pub fn refusals() -> &'static [Refusal] {
    &table().refusals
}

/// The brand names phishing borrows.
pub fn brands() -> &'static [Brand] {
    &table().brands
}

/// Microsoft Graph, which Microsoft's provider entry holds.
pub fn graph() -> &'static Graph {
    by_id("microsoft")
        .and_then(|provider| provider.graph.as_ref())
        .expect("providers.toml gives Microsoft a Graph")
}

/// Whether `host` is `domain` or a subdomain of it.
///
/// `ends_with(domain)` is the version of this that treats `evil-office365.com` as Microsoft. The
/// dot is what makes a suffix match mean "inside that domain" rather than "spelled similarly".
fn under(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Tls;

    fn lower_domain(domain: &str) -> bool {
        !domain.is_empty()
            && domain == domain.to_ascii_lowercase()
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && !domain.contains("://")
            && !domain.contains('/')
            && domain.contains('.')
    }

    fn https(url: &str) -> bool {
        url::Url::parse(url).is_ok_and(|url| url.scheme() == "https" && url.host().is_some())
    }

    /// Every entry reads back and is consistent with the rest of the file.
    #[test]
    fn every_provider_is_consistent() {
        let mut seen = Vec::new();
        for provider in all() {
            let id = provider.id.as_str();
            assert!(!seen.contains(&id), "{id} twice");
            seen.push(id);
            assert!(
                !provider.name.is_empty() && !provider.short.is_empty(),
                "{id}"
            );
            for domain in provider
                .domains
                .iter()
                .chain(&provider.addresses)
                .chain(&provider.tenants)
                .chain(&provider.exchangers)
                .chain(&provider.also_signs_as)
                .chain(&provider.issuer_hosts)
            {
                assert!(lower_domain(domain), "{id}: {domain:?}");
            }
            if let Some(icon) = &provider.icon {
                assert!(https(icon), "{id}: icon {icon:?}");
            }
            for scope in &provider.scopes {
                assert!(!scope.is_empty() && !scope.contains(' '), "{id}: {scope:?}");
            }
            for server in provider.imap.iter().chain(&provider.smtp) {
                assert!(lower_domain(&server.host), "{id}: {:?}", server.host);
                assert!(server.port != 0, "{id}");
                assert_ne!(
                    server.tls,
                    Tls::Plaintext,
                    "{id}: a server in the table is never plain"
                );
                // A provider's own servers lie under its own domains.
                assert!(
                    provider.domains.iter().any(|d| under(&server.host, d)),
                    "{id}: {} is under none of its domains",
                    server.host
                );
            }
            if provider.issuer.is_some() {
                assert!(
                    !provider.issuer_hosts.is_empty(),
                    "{id}: an issuer with no host"
                );
                assert!(
                    !provider.scopes.is_empty(),
                    "{id}: an issuer with no scopes"
                );
                let oauth = provider.oauth.as_ref().expect(id);
                assert!(https(&oauth.authorize) && https(&oauth.token), "{id}");
                for pages in &oauth.everyone {
                    assert!(https(&pages.authorize) && https(&pages.token), "{id}");
                }
            } else {
                assert!(
                    provider.scopes.is_empty()
                        && provider.issuer_hosts.is_empty()
                        && provider.oauth.is_none(),
                    "{id}"
                );
            }
            if provider.passwords != Passwords::Accepted {
                assert!(
                    !provider.domains.is_empty(),
                    "{id}: a warning with no host to give it at"
                );
            }
            if let Some(scope) = &provider.smtp_scope {
                assert!(provider.scopes.contains(scope), "{id}: {scope}");
            }
            if !provider.addresses.is_empty() || !provider.exchangers.is_empty() {
                assert!(
                    provider.imap.is_some() && provider.smtp.is_some(),
                    "{id}: no servers"
                );
            }
            if let Some(tenant) = &provider.consumer_tenant {
                assert!(uuid::Uuid::parse_str(tenant).is_ok(), "{id}: {tenant}");
            }
            assert!(provider.max_connections != Some(0), "{id}");
            for folder in &provider.folders {
                assert!(!folder.path.is_empty(), "{id}");
            }
        }
    }

    /// No domain is claimed by two providers, or the first would silently win.
    #[test]
    fn a_domain_belongs_to_one_provider() {
        let mut claimed: Vec<(&str, &str)> = Vec::new();
        for provider in all() {
            for domain in [&provider.domains, &provider.addresses, &provider.tenants]
                .into_iter()
                .flatten()
            {
                for (other, id) in &claimed {
                    assert!(
                        *id == provider.id.as_str()
                            || !under(domain, other) && !under(other, domain),
                        "{} and {id} both claim {domain}",
                        provider.id
                    );
                }
                claimed.push((domain, provider.id.as_str()));
            }
        }
    }

    /// Each issuer has exactly one provider, and the list the window shows is not empty and ends
    /// with the address that takes any server.
    #[test]
    fn issuers_and_the_offered_list_are_whole() {
        for issuer in [OAuthIssuer::Google, OAuthIssuer::Microsoft] {
            let owners = all()
                .iter()
                .filter(|p| p.issuer.as_ref() == Some(&issuer))
                .count();
            assert_eq!(owners, 1, "{issuer:?}");
        }
        assert_eq!(
            offered().last().map(|p| p.id.as_str()),
            Some("generic-imap")
        );
    }

    #[test]
    fn graph_is_whole() {
        let graph = graph();
        assert_eq!(graph.host, graph.host.to_ascii_lowercase());
        assert!(https(&graph.origin) && https(&graph.root) && https(&graph.me));
        assert!(graph.root.starts_with(&graph.origin));
        for scope in [
            &graph.profile_scope,
            &graph.send_scope,
            &graph.write_scope,
            &graph.settings_scope,
        ] {
            assert!(graph.scopes.contains(scope), "{scope}");
        }
        assert_eq!(
            graph.scopes.last().map(String::as_str),
            Some("offline_access")
        );
        let mut unique = graph.scopes.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), graph.scopes.len());
    }

    #[test]
    fn refusals_are_specific() {
        for refusal in refusals() {
            assert!(
                refusal.code.is_some() || refusal.text.is_some(),
                "{}",
                refusal.cause
            );
            if let Some(code) = &refusal.code {
                assert!(
                    code.split('.').count() == 3
                        && code.split('.').all(|n| n.parse::<u16>().is_ok()),
                    "{code}"
                );
            }
            if let Some(text) = &refusal.text {
                assert_eq!(*text, text.to_uppercase(), "a phrase is upper case: {text}");
            }
        }
    }

    #[test]
    fn brands_are_registered_domains_of_known_words() {
        for brand in brands() {
            assert_eq!(brand.word, brand.word.to_lowercase());
            assert!(!brand.domains.is_empty(), "{}", brand.word);
            for domain in &brand.domains {
                assert!(lower_domain(domain), "{}: {domain:?}", brand.word);
            }
        }
    }

    #[test]
    fn a_host_is_under_a_domain_by_whole_labels() {
        for (host, provider) in [
            ("imap.gmail.com", Some("google")),
            ("IMAP.GMAIL.COM.", Some("google")),
            ("gmail.com", Some("google")),
            ("smtp.googlemail.com", Some("google")),
            ("outlook.office365.com", Some("microsoft")),
            ("outlook.office.com", Some("microsoft")),
            ("smtp-mail.outlook.com", Some("microsoft")),
            ("evil-gmail.com", None),
            ("gmail.com.evil.test", None),
            ("notgmail.com", None),
            ("evil-office365.com", None),
            ("", None),
        ] {
            assert_eq!(by_host(host).map(|p| p.id.as_str()), provider, "{host}");
        }
    }

    #[test]
    fn an_address_is_a_providers_by_its_whole_domain_or_its_tenant() {
        for (domain, want) in [
            ("Gmail.com", Some(("google", Claim::Own))),
            ("hotmail.com", Some(("microsoft", Claim::Own))),
            ("onmicrosoft.com", Some(("microsoft", Claim::Tenant))),
            (
                "contoso.onmicrosoft.com",
                Some(("microsoft", Claim::Tenant)),
            ),
            ("mac.com", Some(("icloud", Claim::Own))),
            ("sub.gmail.com", None),
            ("notonmicrosoft.com", None),
            // A server's domain, where nobody has an address.
            ("office365.com", None),
        ] {
            let got = claiming(domain).map(|(p, claim)| (p.id.as_str(), claim));
            assert_eq!(got, want, "{domain}");
        }
    }

    #[test]
    fn a_provider_signs_in_the_one_way_its_entry_says() {
        for (id, want) in [
            ("google", SignIn::Browser(OAuthIssuer::Google)),
            ("microsoft", SignIn::Browser(OAuthIssuer::Microsoft)),
            ("fastmail", SignIn::AppPassword),
            ("icloud", SignIn::AppPassword),
            ("yahoo", SignIn::AppPassword),
            ("gmx", SignIn::Password),
            ("generic-imap", SignIn::Password),
        ] {
            assert_eq!(by_id(id).map(Provider::sign_in), Some(want), "{id}");
        }
    }

    #[test]
    fn a_refusal_needs_every_part_it_names() {
        let code = Refusal {
            cause: "x".to_owned(),
            code: Some("5.7.139".to_owned()),
            text: None,
        };
        assert!(code.matches("535 5.7.139 Authentication unsuccessful"));
        assert!(!code.matches("535 5.7.1399 nope"));
        assert!(!code.matches("535 15.7.139 nope"));
        let both = Refusal {
            cause: "x".to_owned(),
            code: Some("5.7.3".to_owned()),
            text: Some("STARTTLS".to_owned()),
        };
        assert!(both.matches("530 5.7.3 Must issue a starttls command first"));
        assert!(!both.matches("530 5.7.3 Something else"));
        assert!(!both.matches("starttls"));
    }
}
