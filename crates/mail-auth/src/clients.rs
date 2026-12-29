//! Which OAuth client this installation signs in as.
//!
//! A client id is deployment configuration, not a property of an account (`AuthPlan::OAuth`
//! carries none), so it is looked up by issuer in mailo's own file, `oauth.json`. A sign-in whose
//! client was typed in the environment writes it there ([`remember`]), because nothing else will
//! have the id when the access token is renewed an hour later. A provider the person added names its
//! client in its own row ([`added`]), and is never in that file. A build can carry one of its own
//! ([`built_in`]), which any of those is used before, and which is not written there either: the
//! next build may carry another.

use crate::oauth::Endpoints;
use crate::{CredentialError, SecretText};
use mail_domain::OAuthIssuer;
use mail_domain::providers::{self, Provider, Providers};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// One registered OAuth client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClient {
    pub issuer: OAuthIssuer,
    pub client_id: String,
    /// The secret an issuer gives every installed client (Google's desktop ones): the same for
    /// everyone who has the build, and not the person's credential. Microsoft's have none.
    pub client_secret: Option<SecretText>,
    /// Where its sign-in and renewals go: the issuer's own, or another tenant's or a sovereign
    /// cloud's where the file it is kept in says so.
    pub endpoints: Endpoints,
    /// Names and values the sign-in page is asked beyond the standard.
    pub parameters: Vec<(String, String)>,
    /// Who says whose account signed in.
    pub whose: Whose,
}

/// Where a sign-in is asked whose account it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whose {
    /// At this address, with the sign-in's own access token (OpenID Connect's userinfo).
    Userinfo(String),
    /// At this address, Graph's `/me`, with a token minted for it.
    Graph(String),
}

/// The clients at hand, one for each issuer that has any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientRegistry(Vec<OAuthClient>);

impl ClientRegistry {
    /// These and `more`, of issuers it has none for.
    pub fn with(self, more: &[OAuthClient]) -> Self {
        ClientRegistry(first_of_each(
            self.0.into_iter().chain(more.iter().cloned()),
        ))
    }
}

/// `oauth.json` in mailo's config directory.
pub fn recorded_path() -> Option<PathBuf> {
    Some(crate::places::dir(crate::places::Place::Config)?.join("oauth.json"))
}

/// The registry `oauth.json` at `recorded` holds. One that does not exist is empty; one that is
/// damaged is an error, never read as empty (that would report a configured client as missing).
/// Nothing is written.
pub fn load(recorded: Option<&Path>) -> Result<ClientRegistry, CredentialError> {
    let clients = Recorded::read(recorded)?.clients()?;
    Ok(ClientRegistry(first_of_each(clients.into_iter())))
}

/// Record the client an account signed in with in `oauth.json`, so it can be renewed later.
/// Returns where it was written, or `None` when this machine has no config directory.
pub fn remember(
    recorded: Option<&Path>,
    client: &OAuthClient,
) -> Result<Option<PathBuf>, CredentialError> {
    let Some(path) = recorded else {
        return Ok(None);
    };
    // Read again rather than overwritten: a second account with another issuer must not erase the
    // first one's row.
    let mut file = Recorded::read(Some(path))?;
    file.put(client)?;
    file.write(path)?;
    Ok(Some(path.to_owned()))
}

/// A registry of exactly `clients`, for a caller that has them in hand.
pub fn registry_of(clients: Vec<OAuthClient>) -> ClientRegistry {
    ClientRegistry(clients)
}

/// The client for `issuer`, if this installation has one.
pub fn client<'a>(registry: &'a ClientRegistry, issuer: &OAuthIssuer) -> Option<&'a OAuthClient> {
    registry.0.iter().find(|client| client.issuer == *issuer)
}

/// Whether this installation can sign a personal Microsoft account (Outlook.com, Hotmail) in:
/// it has a Microsoft client, and that client signs in on an endpoint that takes personal
/// accounts (`common` or `consumers`) rather than the table's `organizations`. With none,
/// or with placeholders only, it cannot, and a personal address is told why.
pub fn personal_microsoft_ready(registry: &ClientRegistry) -> bool {
    client(registry, &OAuthIssuer::Microsoft).is_some_and(|client| {
        ["/common/", "/consumers/"]
            .iter()
            .any(|tenant| client.endpoints.authorize.as_str().contains(tenant))
    })
}

/// A client of `issuer`'s at the server the provider table has for it: one a person typed in
/// (`MAILO_OAUTH_CLIENT_ID`), or kept in a file. `None` for an issuer a person added, whose client
/// is in the row that added it ([`added`]).
pub fn entry(
    issuer: &OAuthIssuer,
    client_id: &str,
    client_secret: Option<&str>,
) -> Option<OAuthClient> {
    at(providers::by_issuer(issuer)?, client_id, client_secret)
}

/// The Microsoft client this mailo was built with (`MAILO_MICROSOFT_CLIENT_ID` when it was
/// compiled, as the release workflow does); `None` for one built without. Registered for personal
/// accounts and any organisation's. Its id is public: whoever has the program can read it.
pub fn built_in() -> Option<OAuthClient> {
    for_everyone(
        &OAuthIssuer::Microsoft,
        option_env!("MAILO_MICROSOFT_CLIENT_ID")?,
    )
}

/// A client of `issuer`'s registered for every kind of account it has. `None` for a blank id, which
/// is what a build is given where the id is not at hand.
fn for_everyone(issuer: &OAuthIssuer, client_id: &str) -> Option<OAuthClient> {
    let client_id = Some(client_id.trim()).filter(|id| !id.is_empty())?;
    let pages = providers::by_issuer(issuer)?
        .oauth
        .as_ref()?
        .everyone
        .as_ref()?;
    Some(OAuthClient {
        // The table's own, which its tests read: there is no fault here to tell.
        endpoints: Endpoints::parse(&pages.authorize, &pages.token).ok()?,
        ..entry(issuer, client_id, None)?
    })
}

/// The clients of the providers a person added, each registered in its own row.
pub fn added(providers: &Providers) -> Vec<OAuthClient> {
    providers
        .added()
        .iter()
        .filter_map(|provider| {
            let registered = provider.oauth.as_ref()?.client.as_ref()?;
            at(provider, &registered.id, registered.secret.as_deref())
        })
        .collect()
}

/// A client registered with `provider`'s authorization server, when it has one. A row's addresses
/// were checked as it was read, by the same rule or a stricter one.
fn at(provider: &Provider, client_id: &str, client_secret: Option<&str>) -> Option<OAuthClient> {
    let server = provider.oauth.as_ref()?;
    Some(OAuthClient {
        issuer: provider.issuer.clone()?,
        client_id: client_id.to_owned(),
        client_secret: client_secret.map(SecretText::new),
        // Checked as the row or the table was read, so there is no fault here to tell.
        endpoints: Endpoints::parse(&server.authorize, &server.token).ok()?,
        parameters: server.parameters.clone(),
        whose: match &server.userinfo {
            Some(address) => Whose::Userinfo(address.clone()),
            None => Whose::Graph(providers::graph().me.clone()),
        },
    })
}

/// A client read from a file, at `endpoints` where it names some.
fn kept(
    issuer: &OAuthIssuer,
    client_id: &str,
    client_secret: Option<&str>,
    endpoints: Option<Endpoints>,
) -> Result<OAuthClient, mail_net::Source> {
    let own = entry(issuer, client_id, client_secret)
        .ok_or_else(|| format!("{:?} is not an issuer this file is for", issuer.as_str()))?;
    Ok(match endpoints {
        Some(endpoints) => OAuthClient { endpoints, ..own },
        None => own,
    })
}

fn first_of_each(clients: impl Iterator<Item = OAuthClient>) -> Vec<OAuthClient> {
    clients.fold(Vec::new(), |mut kept, client| {
        if !kept.iter().any(|held| held.issuer == client.issuer) {
            kept.push(client);
        }
        kept
    })
}

/// `oauth.json` as it stands. Kept as JSON, so what this build does not read is written back.
struct Recorded(Value);

/// One of its `registrations`.
#[derive(Deserialize)]
struct Registration {
    issuer: OAuthIssuer,
    client_id: String,
    client_secret: Option<SecretText>,
    endpoints: Option<RegisteredEndpoints>,
}

#[derive(Deserialize)]
struct RegisteredEndpoints {
    auth: String,
    token: String,
}

impl Recorded {
    fn read(path: Option<&Path>) -> Result<Self, CredentialError> {
        let empty = || Self(json!({}));
        let Some(path) = path else {
            return Ok(empty());
        };
        let Some(text) = text(path)? else {
            return Ok(empty());
        };
        let file = Self(serde_json::from_str(&text).map_err(unreadable(path))?);
        if !file.0.is_object() {
            return Err(unreadable(path)("not a registry of clients"));
        }
        // Read now, so a damaged row is reported with the file's name.
        file.registered().map_err(unreadable(path))?;
        Ok(file)
    }

    fn clients(&self) -> Result<Vec<OAuthClient>, CredentialError> {
        self.registered()
            .map_err(unreadable(Path::new("oauth.json")))
    }

    fn registered(&self) -> Result<Vec<OAuthClient>, mail_net::Source> {
        #[derive(Deserialize)]
        struct File {
            #[serde(default)]
            registrations: Vec<Value>,
        }
        let rows = File::deserialize(&self.0)?.registrations;
        rows.into_iter()
            .filter(|row| names_a_known_issuer(row.get("issuer")))
            .map(|row| {
                let row: Registration = serde_json::from_value(row)?;
                let endpoints = row
                    .endpoints
                    .map(|at| Endpoints::parse(&at.auth, &at.token))
                    .transpose()?;
                let secret = row.client_secret.as_ref().map(SecretText::expose);
                kept(&row.issuer, &row.client_id, secret, endpoints)
            })
            .collect()
    }

    /// Put `client` in, in the place of its issuer's row.
    fn put(&mut self, client: &OAuthClient) -> Result<(), CredentialError> {
        let issuer = serde_json::to_value(&client.issuer).map_err(CredentialError::Encode)?;
        let mut row = json!({ "issuer": issuer, "client_id": client.client_id });
        if let Some(secret) = &client.client_secret {
            row["client_secret"] = secret.expose().into();
        }
        let own = entry(&client.issuer, &client.client_id, None).map(|own| own.endpoints);
        let at = &client.endpoints;
        if own.as_ref() != Some(at) {
            row["endpoints"] = json!({ "auth": at.authorize.as_str(), "token": at.token.as_str() });
        }
        if !self.0["registrations"].is_array() {
            self.0["registrations"] = json!([]);
        }
        let rows = self.0["registrations"]
            .as_array_mut()
            .unwrap_or_else(|| unreachable!("made an array above"));
        match rows.iter_mut().find(|r| r["issuer"] == issuer) {
            Some(held) => *held = row,
            None => rows.push(row),
        }
        Ok(())
    }

    /// Written for its owner alone, and through a rename, so a crash cannot leave it half-written
    /// with every client in it lost.
    fn write(&self, path: &Path) -> Result<(), CredentialError> {
        use std::io::Write as _;
        let at = |path: &Path| {
            let path = path.to_owned();
            move |source| CredentialError::Io { path, source }
        };
        let body = serde_json::to_string_pretty(&self.0).map_err(CredentialError::Encode)?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(at(folder))?;
        }
        let mut file = atomic_write_file::AtomicWriteFile::open(path).map_err(at(path))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(at(path))?;
        }
        file.write_all(body.as_bytes())
            .and_then(|()| file.commit())
            .map_err(at(path))
    }
}

/// Whether a row is one to read: false only for one that names an issuer not in the provider table.
/// A row that names none is damaged, and reading it says so.
fn names_a_known_issuer(issuer: Option<&Value>) -> bool {
    issuer.is_none_or(|issuer| {
        OAuthIssuer::deserialize(issuer).is_ok_and(|issuer| providers::by_issuer(&issuer).is_some())
    })
}

fn unreadable<E: Into<mail_net::Source>>(path: &Path) -> impl FnOnce(E) -> CredentialError {
    let path = path.to_owned();
    move |source| CredentialError::Unreadable {
        path,
        source: source.into(),
    }
}

fn text(path: &Path) -> Result<Option<String>, CredentialError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(CredentialError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(registry: &ClientRegistry, issuer: &OAuthIssuer) -> Option<String> {
        client(registry, issuer).map(|c| c.client_id.clone())
    }

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn a_recorded_client_keeps_its_secret_and_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let recorded = r#"{"registrations":[
            {"issuer":"google","client_id":"g","client_secret":"GOCSPX-x"},
            {"issuer":"microsoft","client_id":"m","endpoints":
              {"auth":"https://login.microsoftonline.us/a","token":"https://login.microsoftonline.us/t"}}]}"#;
        let registry = load(Some(&write(dir.path(), "oauth.json", recorded))).unwrap();
        let google = client(&registry, &OAuthIssuer::Google).unwrap();
        assert_eq!(google.client_secret.as_ref().unwrap().expose(), "GOCSPX-x");
        let microsoft = client(&registry, &OAuthIssuer::Microsoft).unwrap();
        assert_eq!(
            microsoft.endpoints.token.as_str(),
            "https://login.microsoftonline.us/t"
        );
    }

    #[test]
    fn the_builds_own_client_takes_personal_accounts_and_gives_way_to_a_recorded_one() {
        let own = for_everyone(&OAuthIssuer::Microsoft, " mailo ").unwrap();
        assert_eq!(own.client_id, "mailo");
        let alone = ClientRegistry::default().with(std::slice::from_ref(&own));
        assert!(personal_microsoft_ready(&alone));

        let dir = tempfile::tempdir().unwrap();
        let recorded = r#"{"registrations":[{"issuer":"microsoft","client_id":"theirs"}]}"#;
        let theirs = load(Some(&write(dir.path(), "oauth.json", recorded))).unwrap();
        let both = theirs.with(&[own]);
        assert_eq!(
            id(&both, &OAuthIssuer::Microsoft).as_deref(),
            Some("theirs")
        );
        assert!(!personal_microsoft_ready(&both));

        assert_eq!(for_everyone(&OAuthIssuer::Microsoft, ""), None);
        assert_eq!(for_everyone(&OAuthIssuer::Google, "g"), None);
    }

    #[test]
    fn a_missing_file_is_an_empty_registry_and_a_damaged_one_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let registry = load(Some(&dir.path().join("absent"))).unwrap();
        assert_eq!(registry, ClientRegistry::default());
        for damaged in [
            "{ not json",
            "[]",
            r#"{"registrations":[{"issuer":"google"}]}"#,
            r#"{"registrations":[{"client_id":"x"}]}"#,
        ] {
            let path = write(dir.path(), "oauth.json", damaged);
            let error = load(Some(&path)).unwrap_err().to_string();
            assert!(error.contains("unreadable"), "{error}");
        }
    }

    #[test]
    fn remember_replaces_per_issuer_and_leaves_no_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mailo").join("oauth.json");
        let put = |issuer, id: &str, secret| {
            remember(Some(&path), &entry(&issuer, id, secret).unwrap()).unwrap();
        };
        put(OAuthIssuer::Google, "first", Some("GOCSPX-x"));
        put(OAuthIssuer::Microsoft, "ms", None);
        put(OAuthIssuer::Google, "second", None);
        let registry = load(Some(&path)).unwrap();
        assert_eq!(
            client(&registry, &OAuthIssuer::Google),
            Some(&entry(&OAuthIssuer::Google, "second", None).unwrap())
        );
        assert_eq!(
            id(&registry, &OAuthIssuer::Microsoft).as_deref(),
            Some("ms")
        );
        let folder = std::fs::read_dir(path.parent().unwrap()).unwrap();
        assert_eq!(folder.count(), 1);
        let x = entry(&OAuthIssuer::Google, "x", None).unwrap();
        assert_eq!(remember(None, &x).unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "mode is {mode:o}");
        }
    }
}
