//! Providers a person adds, in a file of their own, beside the ones the program knows.
//!
//! The file only adds. It is an ordinary file any program of the person's can write, so a row that
//! would answer for a provider already in the table (its id, its name, a domain or a server of
//! its) is refused, and so is a server with no TLS. What decides whom to trust (brands, whose
//! signature on a message counts, icons, Graph) reads the built-in table and never a row of these.

use super::{Claim, OAuth, Passwords, Provider, ProviderId, Registered, all, brands, under};
use crate::account::{Endpoint, IssuerName, OAuthIssuer, Tls};
use serde::Deserialize;
use std::collections::HashSet;

/// Every provider an address can be at: the built-in ones, then the person's own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Providers {
    added: Vec<Provider>,
}

/// Why a file of added providers is not used. None of its rows is, so that a file is never half
/// in force.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BadProviders {
    #[error("not a list of providers: {0}")]
    Unreadable(String),
    #[error("provider {id:?}: {why}")]
    Row { id: String, why: Refused },
}

/// What is wrong with one row.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("an id is lower-case letters, digits and hyphens")]
    Id,
    #[error("the id is already a provider's")]
    TakenId,
    #[error("the name {0:?} is already a provider's or a well-known company's")]
    TakenName(String),
    #[error("it lists no address domain")]
    NoAddresses,
    #[error("{0:?} is not a lower-case domain name")]
    Domain(String),
    #[error("{0} belongs to a provider mailo already knows")]
    TakenDomain(String),
    #[error("{0} must be reached over TLS")]
    NoTls(String),
    #[error("{0:?} is not an https address with nothing after its path")]
    NotHttps(String),
    #[error("its sign-in names no scope")]
    NoScopes,
    #[error("its sign-in names no client_id")]
    NoClientId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    provider: Vec<Row>,
}

/// The fields a person's row may have.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    id: String,
    name: String,
    addresses: Vec<String>,
    #[serde(default)]
    exchangers: Vec<String>,
    #[serde(default)]
    passwords: Passwords,
    imap: Endpoint,
    smtp: Endpoint,
    oauth: Option<BrowserSignIn>,
}

/// How a person's provider signs in in the browser, with the program they registered there.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserSignIn {
    authorize: String,
    token: String,
    /// Where the access token reads the address that signed in (OpenID Connect's userinfo).
    userinfo: String,
    scopes: Vec<String>,
    #[serde(default)]
    parameters: Vec<(String, String)>,
    client_id: String,
    client_secret: Option<String>,
}

/// What is wrong with `text` and on which line, without the line itself, which `why` quotes when
/// shown: it may be the one that holds a client secret, and this is logged.
fn at_line(text: &str, why: &toml::de::Error) -> String {
    let before = why.span().and_then(|span| text.get(..span.start));
    match before {
        Some(before) => format!(
            "line {}: {}",
            before.matches('\n').count() + 1,
            why.message()
        ),
        None => why.message().to_owned(),
    }
}

impl Providers {
    /// The built-in providers and the ones `text`, a TOML file of `[[provider]]` tables, adds.
    pub fn with(text: &str) -> Result<Providers, BadProviders> {
        let file: File =
            toml::from_str(text).map_err(|why| BadProviders::Unreadable(at_line(text, &why)))?;
        let mut seen = HashSet::new();
        let added = file
            .provider
            .into_iter()
            .map(|row| {
                let id = row.id.clone();
                let fresh = seen.insert(id.clone());
                check(&row)
                    .and_then(|()| fresh.then_some(()).ok_or(Refused::TakenId))
                    .map(|()| row.provider())
                    .map_err(|why| BadProviders::Row { id, why })
            })
            .collect::<Result<_, _>>()?;
        Ok(Providers { added })
    }

    /// Every provider, the built-in ones first.
    pub fn iter(&self) -> impl Iterator<Item = &Provider> {
        all().iter().chain(&self.added)
    }

    /// The providers the add-account list shows, the one that takes any address last.
    pub fn offered(&self) -> impl Iterator<Item = &Provider> {
        let any = |provider: &&Provider| provider.addresses.is_empty();
        let shown = || self.iter().filter(|provider| provider.offered);
        shown().filter(move |p| !any(p)).chain(shown().filter(any))
    }

    /// The provider that reads its mail through `issuer`: none for one whose row was taken out.
    pub fn by_issuer(&self, issuer: &OAuthIssuer) -> Option<&Provider> {
        self.iter()
            .find(|provider| provider.issuer.as_ref() == Some(issuer))
    }

    /// The providers the person added.
    pub fn added(&self) -> &[Provider] {
        &self.added
    }

    /// The provider whose own domain an address at `domain` is at, and whose the address is. A
    /// domain no provider lists, someone's own, is nobody's here: only a lookup finds who hosts it.
    pub fn claiming(&self, domain: &str) -> Option<(&Provider, Claim)> {
        let domain = domain.to_ascii_lowercase();
        self.iter()
            .find_map(|provider| Some((provider, provider.claims(&domain)?)))
    }
}

impl Row {
    fn provider(self) -> Provider {
        let (issuer, scopes, oauth) = match self.oauth {
            Some(at) => (
                Some(OAuthIssuer::Named(IssuerName::of(&self.id))),
                at.scopes,
                Some(OAuth {
                    authorize: at.authorize,
                    token: at.token,
                    parameters: at.parameters,
                    userinfo: Some(at.userinfo),
                    everyone: None,
                    client: Some(Registered {
                        id: at.client_id,
                        secret: at.client_secret,
                    }),
                }),
            ),
            None => (None, Vec::new(), None),
        };
        Provider {
            short: self.id.clone(),
            id: ProviderId(self.id),
            name: self.name,
            label: None,
            offered: true,
            issuer,
            issuer_hosts: Vec::new(),
            domains: Vec::new(),
            addresses: self.addresses,
            tenants: Vec::new(),
            exchangers: self.exchangers,
            also_signs_as: Vec::new(),
            scopes,
            passwords: self.passwords,
            files_sent: false,
            icon: None,
            max_connections: None,
            smtp_scope: None,
            consumer_tenant: None,
            imap: Some(self.imap),
            smtp: Some(self.smtp),
            folders: Vec::new(),
            archive_folder: None,
            contacts: None,
            graph: None,
            oauth,
        }
    }
}

fn check(row: &Row) -> Result<(), Refused> {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if row.id.is_empty() || !row.id.chars().all(plain) {
        return Err(Refused::Id);
    }
    if all().iter().any(|known| known.id.as_str() == row.id) {
        return Err(Refused::TakenId);
    }
    if name_is_taken(&row.name) {
        return Err(Refused::TakenName(row.name.clone()));
    }
    if row.addresses.is_empty() {
        return Err(Refused::NoAddresses);
    }
    row.addresses
        .iter()
        .chain(&row.exchangers)
        .try_for_each(|domain| free(domain))?;
    [&row.imap, &row.smtp].into_iter().try_for_each(|server| {
        free(&server.host)?;
        match server.tls {
            Tls::Implicit | Tls::StartTlsRequired => Ok(()),
            Tls::Plaintext => Err(Refused::NoTls(server.host.clone())),
        }
    })?;
    row.oauth.as_ref().map_or(Ok(()), browser)
}

/// A sign-in page may be anywhere but where a known provider's is: a row that sent a person to
/// Google's page, or a token to its server, would sign in as that provider.
fn browser(at: &BrowserSignIn) -> Result<(), Refused> {
    [&at.authorize, &at.token, &at.userinfo]
        .into_iter()
        .try_for_each(|address| {
            let bad = || Refused::NotHttps(address.clone());
            let url = url::Url::parse(address).map_err(|_| bad())?;
            let plain = url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none();
            if !plain {
                return Err(bad());
            }
            free(url.host_str().ok_or_else(bad)?)
        })?;
    if at.scopes.is_empty() {
        return Err(Refused::NoScopes);
    }
    if at.client_id.trim().is_empty() {
        return Err(Refused::NoClientId);
    }
    Ok(())
}

/// Whether `name` is empty, or reads as a provider of the table or a brand phishing borrows.
fn name_is_taken(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    name.is_empty()
        || all().iter().any(|known| {
            [known.name.as_str(), known.label()]
                .map(str::to_lowercase)
                .contains(&name)
        })
        || words.any(|word| brands().iter().any(|brand| brand.word == word))
}

/// `domain` is a domain name, and neither under nor above one that is a known provider's or
/// brand's: a row for `com` would answer for `gmail.com`.
fn free(domain: &str) -> Result<(), Refused> {
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    if !domain.contains('.') || !domain.split('.').all(label) {
        return Err(Refused::Domain(domain.to_owned()));
    }
    let theirs = all().iter().flat_map(|known| {
        [
            &known.domains,
            &known.addresses,
            &known.tenants,
            &known.exchangers,
            &known.issuer_hosts,
            &known.also_signs_as,
        ]
        .into_iter()
        .flatten()
        .chain(known.imap.iter().chain(&known.smtp).map(|at| &at.host))
        .map(String::as_str)
        .chain(known.oauth.iter().flat_map(OAuth::hosts))
    });
    let mut taken = theirs.chain(
        brands()
            .iter()
            .flat_map(|brand| brand.domains.iter().map(String::as_str)),
    );
    match taken.any(|known| under(domain, known) || under(known, domain)) {
        true => Err(Refused::TakenDomain(domain.to_owned())),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::SignIn;
    use super::*;
    use crate::AuthPlan;

    const HOME: &str = r#"
        [[provider]]
        id = "home"
        name = "Home Server"
        addresses = ["home.example"]
        exchangers = ["mx.home.example"]
        imap = { host = "imap.home.example", port = 993, tls = "implicit" }
        smtp = { host = "smtp.home.example", port = 587, tls = "start_tls_required" }
    "#;

    #[test]
    fn a_row_is_offered_and_claims_its_domain_and_the_built_in_ones_stay_as_they_are() {
        let providers = Providers::with(HOME).unwrap();
        let (found, claim) = providers.claiming("Home.Example").unwrap();
        assert_eq!((found.id.as_str(), claim), ("home", Claim::Own));
        assert_eq!(
            providers.claiming("gmail.com").unwrap().0.id.as_str(),
            "google"
        );
        assert!(providers.iter().take(all().len()).eq(all()));
        let ids: Vec<&str> = providers.offered().map(|p| p.id.as_str()).collect();
        assert_eq!(ids[ids.len() - 2..], ["home", "generic-imap"]);
        assert!(Providers::default().claiming("home.example").is_none());
    }

    #[test]
    fn with_nothing_added_the_list_is_the_built_in_one() {
        for providers in [Providers::default(), Providers::with("").unwrap()] {
            assert!(providers.offered().eq(super::super::offered()));
        }
    }

    #[test]
    fn a_row_that_would_answer_for_a_known_provider_or_send_in_the_clear_is_refused() {
        let taken = |domain: &str| Refused::TakenDomain(domain.to_owned());
        for (from, to, why) in [
            (r#"id = "home""#, r#"id = "google""#, Refused::TakenId),
            (r#"id = "home""#, r#"id = "Home/..""#, Refused::Id),
            (
                "Home Server",
                "iCloud",
                Refused::TakenName("iCloud".to_owned()),
            ),
            (
                "Home Server",
                "yahoo mail",
                Refused::TakenName("yahoo mail".to_owned()),
            ),
            (
                "Home Server",
                "My Google",
                Refused::TakenName("My Google".to_owned()),
            ),
            (r#"["home.example"]"#, "[]", Refused::NoAddresses),
            (
                r#"["home.example"]"#,
                r#"["gmail.com"]"#,
                taken("gmail.com"),
            ),
            (
                r#"["home.example"]"#,
                r#"["corp.onmicrosoft.com"]"#,
                taken("corp.onmicrosoft.com"),
            ),
            (
                r#"["home.example"]"#,
                r#"["paypal.com"]"#,
                taken("paypal.com"),
            ),
            (
                r#"["mx.home.example"]"#,
                r#"["protection.outlook.com"]"#,
                taken("protection.outlook.com"),
            ),
            (
                r#"["mx.home.example"]"#,
                r#"["com"]"#,
                Refused::Domain("com".to_owned()),
            ),
            (
                r#"["home.example"]"#,
                r#"["Home.example"]"#,
                Refused::Domain("Home.example".to_owned()),
            ),
            (
                "imap.home.example",
                "imap.gmail.com",
                taken("imap.gmail.com"),
            ),
            (
                r#"tls = "implicit""#,
                r#"tls = "plaintext""#,
                Refused::NoTls("imap.home.example".to_owned()),
            ),
        ] {
            let text = HOME.replacen(from, to, 1);
            assert_ne!(text, HOME, "{from}");
            let Err(BadProviders::Row { why: got, .. }) = Providers::with(&text) else {
                panic!("{to} was taken");
            };
            assert_eq!(got, why, "{to}");
        }
        let twice = HOME.repeat(2);
        assert!(matches!(
            Providers::with(&twice),
            Err(BadProviders::Row {
                why: Refused::TakenId,
                ..
            })
        ));
    }

    /// What is logged of a file that cannot be read never quotes it: a mistyped field may hold the
    /// client secret, and so may a line whose quote was not closed.
    #[test]
    fn a_file_that_cannot_be_read_is_not_quoted() {
        for line in [
            "client_secrte = \"hush-hush\"",
            "client_secret = \"hush-hush",
        ] {
            let text = format!("[[provider]]\nid = \"home\"\n[provider.oauth]\n{line}\n");
            let why = Providers::with(&text).unwrap_err().to_string();
            assert!(!why.contains("hush"), "{why}");
            assert!(why.contains("line 4"), "{why}");
        }
    }

    #[test]
    fn a_field_a_person_may_not_set_is_refused_with_the_whole_file() {
        for line in [
            "icon = \"https://x.example/i.png\"",
            "issuer = \"google\"",
            "domains = [\"x.example\"]",
        ] {
            let text = format!("{HOME}\n{line}\n");
            assert!(
                matches!(Providers::with(&text), Err(BadProviders::Unreadable(_))),
                "{line}"
            );
        }
    }

    const BROWSER: &str = r#"
        [provider.oauth]
        authorize = "https://login.home.example/authorize"
        token = "https://login.home.example/token"
        userinfo = "https://login.home.example/userinfo"
        scopes = ["mail", "email", "offline_access"]
        client_id = "mailo-at-home"
        client_secret = "not-shown"
    "#;

    #[test]
    fn a_row_with_a_sign_in_page_is_its_own_issuer_at_its_own_servers() {
        let providers = Providers::with(&format!("{HOME}{BROWSER}")).unwrap();
        let (home, _) = providers.claiming("home.example").unwrap();
        let SignIn::Browser(issuer) = home.sign_in() else {
            panic!("{:?}", home.sign_in());
        };
        assert_eq!(issuer.as_str(), "home");
        assert_eq!(providers.by_issuer(&issuer), Some(home));
        assert_eq!(Providers::default().by_issuer(&issuer), None);

        let now = jiff::Timestamp::UNIX_EPOCH;
        let preset = crate::presets::in_the_browser(home, "me@home.example", now).unwrap();
        assert_eq!(
            preset.plan.auth,
            AuthPlan::OAuth {
                issuer,
                scopes: ["mail", "email", "offline_access"]
                    .map(str::to_owned)
                    .into(),
            }
        );
        assert_eq!(
            preset.plan.incoming.served_from().as_deref(),
            Some("imap.home.example")
        );
        // What is kept is the row's id, read back as the same issuer with or without the row.
        let kept = serde_json::to_string(&preset.plan).unwrap();
        assert!(kept.contains(r#""home""#), "{kept}");
        assert_eq!(
            serde_json::from_str::<crate::AccountPlan>(&kept).unwrap(),
            preset.plan
        );
        assert!(!format!("{providers:?}").contains("not-shown"));
    }

    #[test]
    fn a_sign_in_page_at_a_known_provider_or_not_over_https_is_refused() {
        let login = |path: &str| format!("https://login.home.example/{path}");
        for (from, to, why) in [
            (
                login("authorize"),
                "https://accounts.google.com/o/oauth2/v2/auth",
                Refused::TakenDomain("accounts.google.com".to_owned()),
            ),
            (
                login("token"),
                "https://login.microsoftonline.com/common/token",
                Refused::TakenDomain("login.microsoftonline.com".to_owned()),
            ),
            (
                login("userinfo"),
                "https://openidconnect.googleapis.com/v1/userinfo",
                Refused::TakenDomain("openidconnect.googleapis.com".to_owned()),
            ),
            (
                login("token"),
                "http://login.home.example/token",
                Refused::NotHttps("http://login.home.example/token".to_owned()),
            ),
            (
                login("authorize"),
                "https://login.home.example/authorize?client_id=another",
                Refused::NotHttps(
                    "https://login.home.example/authorize?client_id=another".to_owned(),
                ),
            ),
            (
                r#"["mail", "email", "offline_access"]"#.to_owned(),
                "[]",
                Refused::NoScopes,
            ),
            ("mailo-at-home".to_owned(), " ", Refused::NoClientId),
        ] {
            let text = format!("{HOME}{}", BROWSER.replacen(&from, to, 1));
            let Err(BadProviders::Row { why: got, .. }) = Providers::with(&text) else {
                panic!("{to} was taken");
            };
            assert_eq!(got, why, "{to}");
        }
    }
}
