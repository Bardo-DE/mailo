//! Which OAuth client this installation signs in as.
//!
//! A client id is deployment configuration, not a property of an account (`AuthPlan::OAuth`
//! carries none), so it is looked up by issuer in mailo's own file, `oauth.json`. A sign-in whose
//! client was typed in the environment writes it there ([`remember`]), because nothing else will
//! have the id when the access token is renewed an hour later.
//!
//! An installation whose ids were set up in the bardo desktop's `clients.toml` has them taken over
//! once ([`import`]). Until that has happened [`load`] reads them from there, so a sign-in made
//! with one can be renewed either way.

use crate::secrets::oauth::Endpoints;
use crate::secrets::{CredentialError, SecretText};
use account_provider::Issuer;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// One registered OAuth client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClient {
    pub issuer: Issuer,
    pub client_id: String,
    /// The secret an issuer gives every installed client (Google's desktop ones): the same for
    /// everyone who has the build, and not the person's credential. Microsoft's have none.
    pub client_secret: Option<SecretText>,
    /// Endpoints other than the issuer's own: another tenant, a sovereign cloud.
    pub endpoints: Option<Endpoints>,
}

/// The clients at hand, one for each issuer that has any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientRegistry(Vec<OAuthClient>);

/// The files a registry is read from.
#[derive(Debug, Clone, Default)]
pub struct Files {
    /// mailo's own `oauth.json`.
    pub recorded: Option<PathBuf>,
    /// The `clients.toml` a person wrote in the bardo desktop's settings, never written here.
    pub desktop: Option<PathBuf>,
    /// The `clients.toml` that desktop was installed with, never written here.
    pub desktop_shipped: Option<PathBuf>,
}

impl Files {
    /// Where this installation keeps them.
    pub fn here() -> Self {
        let shipped = cfg!(not(any(target_os = "macos", windows)))
            .then(|| PathBuf::from("/usr/share/bardo/accounts/clients.toml"));
        Self {
            recorded: recorded_path(),
            desktop: crate::secrets::places::desktop_accounts().map(|dir| dir.join("clients.toml")),
            desktop_shipped: shipped,
        }
    }
}

/// `oauth.json` in mailo's config directory.
pub fn recorded_path() -> Option<PathBuf> {
    Some(crate::secrets::places::dir(crate::secrets::places::Place::Config)?.join("oauth.json"))
}

/// The registry of this installation.
pub fn load_default() -> Result<ClientRegistry, CredentialError> {
    load(&Files::here())
}

/// The registry from `files`. One that does not exist is empty; one that is damaged is an error,
/// never read as empty (that would report a configured client as missing). Nothing is written.
pub fn load(files: &Files) -> Result<ClientRegistry, CredentialError> {
    let recorded = Recorded::read(files.recorded.as_deref())?;
    let desktops = match recorded.imported() {
        true => Vec::new(),
        false => desktops(files)?,
    };
    let own = recorded.clients()?;
    // Before the import the desktop's win, as they will once it has run.
    Ok(ClientRegistry(first_of_each(
        desktops.into_iter().chain(own),
    )))
}

/// Take the desktop's clients over into `oauth.json`, once: from then on its files are not read.
/// A client of mailo's own that one of them replaces is kept in the file under `replaced`.
/// Returns whether anything was written; with no client to take over, nothing is.
pub fn import(files: &Files) -> Result<bool, CredentialError> {
    let Some(path) = &files.recorded else {
        return Ok(false);
    };
    let mut recorded = Recorded::read(Some(path))?;
    if recorded.imported() {
        return Ok(false);
    }
    let desktops = desktops(files)?;
    if desktops.is_empty() {
        return Ok(false);
    }
    let mut replaced = Vec::new();
    for client in &desktops {
        replaced.extend(recorded.put(client)?);
    }
    if !replaced.is_empty() {
        recorded.0["replaced"] = Value::Array(replaced);
    }
    recorded.0["imported"] = Value::Bool(true);
    recorded.write(path)?;
    Ok(true)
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
pub fn client(registry: &ClientRegistry, issuer: Issuer) -> Option<&OAuthClient> {
    registry.0.iter().find(|client| client.issuer == issuer)
}

/// Whether this installation can sign a personal Microsoft account (Outlook.com, Hotmail) in:
/// it has a Microsoft client, and that client signs in on an endpoint that takes personal
/// accounts (`common` or `consumers`) rather than mailo's default of `organizations`. With none,
/// or with placeholders only, it cannot, and a personal address is told why.
pub fn personal_microsoft_ready(registry: &ClientRegistry) -> bool {
    client(registry, Issuer::Microsoft)
        // A client whose endpoints cannot be worked out signs nobody in, so it takes no personal
        // account either.
        .and_then(|found| endpoints(found).ok())
        .is_some_and(|ends| {
            ["/common/", "/consumers/"]
                .iter()
                .any(|tenant| ends.authorize.as_str().contains(tenant))
        })
}

/// A client a person typed in (`MAILO_OAUTH_CLIENT_ID`).
pub fn entry(issuer: Issuer, client_id: &str, client_secret: Option<&str>) -> OAuthClient {
    OAuthClient {
        issuer,
        client_id: client_id.to_owned(),
        client_secret: client_secret.map(SecretText::new),
        endpoints: None,
    }
}

/// Where to send `client`'s sign-in and renewals: its own endpoints when it names some, else the
/// issuer's.
///
/// mailo's one departure from the issuer's published ones is Microsoft's: `organizations`, not
/// `common`. `common` also accepts personal Outlook.com accounts, which recently created
/// mailboxes are reported to refuse SMTP client authentication for, so a client signs personal
/// accounts in only when its own endpoints say so ([`personal_microsoft_ready`]). An error for an
/// issuer mailo has no mail sign-in for.
pub fn endpoints(client: &OAuthClient) -> Result<Endpoints, CredentialError> {
    if let Some(own) = &client.endpoints {
        return Ok(own.clone());
    }
    match client.issuer {
        Issuer::Google => Ok(published(Issuer::Google)),
        Issuer::Microsoft => Ok(Endpoints::parse(
            "https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize",
            "https://login.microsoftonline.com/organizations/oauth2/v2.0/token",
        )
        .unwrap_or_else(|_| unreachable!("both are literal https addresses"))),
        other => Err(CredentialError::NoMailSignIn(other)),
    }
}

/// The endpoints `issuer` publishes.
fn published(issuer: Issuer) -> Endpoints {
    let at = issuer.endpoints();
    Endpoints::parse(at.authorize.as_str(), at.token.as_str())
        .unwrap_or_else(|_| unreachable!("an issuer's published endpoints are https"))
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
    issuer: Issuer,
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

    fn imported(&self) -> bool {
        self.0.get("imported") == Some(&Value::Bool(true))
    }

    fn clients(&self) -> Result<Vec<OAuthClient>, CredentialError> {
        self.registered()
            .map_err(unreadable(Path::new("oauth.json")))
    }

    fn registered(&self) -> Result<Vec<OAuthClient>, crate::net::Source> {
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
                Ok(OAuthClient {
                    issuer: row.issuer,
                    client_id: row.client_id,
                    client_secret: row.client_secret,
                    endpoints,
                })
            })
            .collect()
    }

    /// Put `client` in, in the place of its issuer's row. Returns the row it replaced, when that
    /// was another client's.
    fn put(&mut self, client: &OAuthClient) -> Result<Option<Value>, CredentialError> {
        let issuer = serde_json::to_value(client.issuer).map_err(CredentialError::Encode)?;
        let mut row = json!({ "issuer": issuer, "client_id": client.client_id });
        if let Some(secret) = &client.client_secret {
            row["client_secret"] = secret.expose().into();
        }
        if let Some(at) = &client.endpoints {
            row["endpoints"] = json!({ "auth": at.authorize.as_str(), "token": at.token.as_str() });
        }
        if !self.0["registrations"].is_array() {
            self.0["registrations"] = json!([]);
        }
        let rows = self.0["registrations"]
            .as_array_mut()
            .unwrap_or_else(|| unreachable!("made an array above"));
        Ok(match rows.iter_mut().find(|r| r["issuer"] == issuer) {
            Some(held) => Some(std::mem::replace(held, row.clone())).filter(|held| *held != row),
            None => {
                rows.push(row);
                None
            }
        })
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

/// The desktop's clients: the person's own, then the ones it was installed with.
fn desktops(files: &Files) -> Result<Vec<OAuthClient>, CredentialError> {
    let read = |path: &Option<PathBuf>| match path {
        Some(path) => match text(path)? {
            Some(text) => desktop_clients(&text).map_err(unreadable(path)),
            None => Ok(Vec::new()),
        },
        None => Ok(Vec::new()),
    };
    // Any program of the person's can write their own file. A row of it may name a client id,
    // never send the sign-in to another server.
    let own = read(&files.desktop)?.into_iter().map(|client| {
        let stays = |at: &Endpoints| !at.leave(&published(client.issuer));
        OAuthClient {
            endpoints: client.endpoints.clone().filter(stays),
            ..client
        }
    });
    Ok(first_of_each(own.chain(read(&files.desktop_shipped)?)))
}

/// The clients a `clients.toml` registers for released programs. It is every program's of that
/// desktop: a row for an issuer this build does not know, or for another build channel, is
/// somebody else's and no reason to refuse the file.
fn desktop_clients(text: &str) -> Result<Vec<OAuthClient>, crate::net::Source> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        client: Vec<toml::Value>,
    }
    #[derive(Deserialize)]
    struct Row {
        issuer: Issuer,
        channel: String,
        client_id: String,
        client_secret: Option<SecretText>,
        endpoints: Option<At>,
    }
    #[derive(Deserialize)]
    struct At {
        authorize: String,
        token: String,
    }
    let rows = toml::from_str::<File>(text)?.client;
    let mut clients: Vec<OAuthClient> = Vec::new();
    for row in rows {
        if !names_a_known_issuer(row.get("issuer")) {
            continue;
        }
        let row = Row::deserialize(row)?;
        if row.channel != "stable" {
            continue;
        }
        if clients.iter().any(|client| client.issuer == row.issuer) {
            // Which of the two applies would be a guess.
            return Err(format!("{:?} is listed twice", row.issuer).into());
        }
        let endpoints = row
            .endpoints
            .map(|at| Endpoints::parse(&at.authorize, &at.token))
            .transpose()?;
        clients.push(OAuthClient {
            issuer: row.issuer,
            client_id: row.client_id,
            client_secret: row.client_secret,
            endpoints,
        });
    }
    Ok(clients)
}

/// Whether a row is one to read: false only for one that names an issuer this build does not know.
/// A row that names none is damaged, and reading it says so.
fn names_a_known_issuer<'de, V>(issuer: Option<&V>) -> bool
where
    V: Clone + serde::Deserializer<'de>,
{
    issuer.is_none_or(|issuer| Issuer::deserialize(issuer.clone()).is_ok())
}

fn unreadable<E: Into<crate::net::Source>>(path: &Path) -> impl FnOnce(E) -> CredentialError {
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

    fn id(registry: &ClientRegistry, issuer: Issuer) -> Option<String> {
        client(registry, issuer).map(|c| c.client_id.clone())
    }

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    const SHIPPED: &str =
        "[[client]]\nissuer = \"microsoft\"\nchannel = \"stable\"\nclient_id = \"shipped-ms\"\n";
    const DESKTOP: &str = "[[client]]\nissuer = \"google\"\nchannel = \"stable\"\n\
                           client_id = \"desktop-g\"\nclient_secret = \"GOCSPX-d\"\n";
    const RECORDED: &str = r#"{"registrations":[
        {"issuer":"google","client_id":"own-g","client_secret":"GOCSPX-x"},
        {"issuer":"microsoft","client_id":"own-ms"},
        {"issuer":"dropbox","client_id":"own-db"},
        {"issuer":"openrouter","client_id":"somebody-elses"}]}"#;

    fn all_three(dir: &Path) -> Files {
        Files {
            recorded: Some(write(dir, "oauth.json", RECORDED)),
            desktop: Some(write(dir, "desktop.toml", DESKTOP)),
            desktop_shipped: Some(write(dir, "shipped.toml", SHIPPED)),
        }
    }

    #[test]
    fn loading_writes_nothing_and_the_desktops_clients_fill_in_first() {
        let dir = tempfile::tempdir().unwrap();
        let files = all_three(dir.path());
        let registry = load(&files).unwrap();
        assert_eq!(
            id(&registry, Issuer::Microsoft).as_deref(),
            Some("shipped-ms")
        );
        assert_eq!(id(&registry, Issuer::Google).as_deref(), Some("desktop-g"));
        assert_eq!(id(&registry, Issuer::Dropbox).as_deref(), Some("own-db"));
        assert_eq!(id(&registry, Issuer::Box), None);
        assert_eq!(
            std::fs::read_to_string(files.recorded.unwrap()).unwrap(),
            RECORDED
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    /// The import changes which file is read and never which client an account is renewed by.
    #[test]
    fn an_import_leaves_the_same_clients_in_mailos_own_file_and_is_made_once() {
        let dir = tempfile::tempdir().unwrap();
        let files = all_three(dir.path());
        let before = load(&files).unwrap();
        assert!(import(&files).unwrap());
        let alone = Files {
            recorded: files.recorded.clone(),
            ..Files::default()
        };
        let after = load(&alone).unwrap();
        for issuer in [Issuer::Google, Issuer::Microsoft, Issuer::Dropbox] {
            assert_eq!(
                client(&after, issuer),
                client(&before, issuer),
                "{issuer:?}"
            );
        }
        let text = std::fs::read_to_string(files.recorded.as_ref().unwrap()).unwrap();
        for kept in ["own-g", "own-ms", "somebody-elses"] {
            assert!(text.contains(kept), "{kept} was lost: {text}");
        }

        // The desktop's files are not looked at again, whatever becomes of them.
        write(dir.path(), "desktop.toml", "[[client");
        assert!(!import(&files).unwrap());
        assert_eq!(load(&files).unwrap(), after);
        // And a client typed since is the one used.
        let typed = entry(Issuer::Google, "typed", None);
        remember(files.recorded.as_deref(), &typed).unwrap();
        assert_eq!(client(&load(&files).unwrap(), Issuer::Google), Some(&typed));
        assert!(!import(&files).unwrap());
    }

    #[test]
    fn an_import_with_nothing_to_take_over_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files {
            recorded: Some(dir.path().join("oauth.json")),
            desktop: Some(dir.path().join("absent")),
            desktop_shipped: None,
        };
        assert!(!import(&files).unwrap());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// The person's own file can be written by any program of theirs, so it may name a client and
    /// not another server; what the system installed may name both.
    #[test]
    fn a_row_of_the_persons_file_cannot_send_a_sign_in_to_another_server() {
        let row = |host: &str, tenant: &str| {
            format!(
                "[[client]]\nissuer = \"microsoft\"\nchannel = \"stable\"\nclient_id = \"ms\"\n\
                 [client.endpoints]\nauthorize = \"https://{host}/{tenant}/a\"\n\
                 token = \"https://{host}/{tenant}/t\"\n"
            )
        };
        let token = |files: Files| {
            let registry = load(&files).unwrap();
            let at = endpoints(client(&registry, Issuer::Microsoft).unwrap()).unwrap();
            at.token.as_str().to_owned()
        };
        let dir = tempfile::tempdir().unwrap();
        let mine = |text: &str| Files {
            desktop: Some(write(dir.path(), "desktop.toml", text)),
            ..Files::default()
        };
        assert_eq!(
            token(mine(&row("login.microsoftonline.com", "common"))),
            "https://login.microsoftonline.com/common/t"
        );
        assert_eq!(
            token(mine(&row("evil.example", "common"))),
            "https://login.microsoftonline.com/organizations/oauth2/v2.0/token"
        );
        assert_eq!(
            token(Files {
                desktop_shipped: Some(write(
                    dir.path(),
                    "shipped.toml",
                    &row("login.microsoftonline.us", "org")
                )),
                ..Files::default()
            }),
            "https://login.microsoftonline.us/org/t"
        );
    }

    #[test]
    fn a_recorded_client_keeps_its_secret_and_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let recorded = r#"{"registrations":[
            {"issuer":"google","client_id":"g","client_secret":"GOCSPX-x"},
            {"issuer":"microsoft","client_id":"m","endpoints":
              {"auth":"https://login.microsoftonline.us/a","token":"https://login.microsoftonline.us/t"}}]}"#;
        let registry = load(&Files {
            recorded: Some(write(dir.path(), "oauth.json", recorded)),
            ..Files::default()
        })
        .unwrap();
        let google = client(&registry, Issuer::Google).unwrap();
        assert_eq!(google.client_secret.as_ref().unwrap().expose(), "GOCSPX-x");
        let microsoft = client(&registry, Issuer::Microsoft).unwrap();
        assert_eq!(
            endpoints(microsoft).unwrap().token.as_str(),
            "https://login.microsoftonline.us/t"
        );
    }

    #[test]
    fn missing_files_are_an_empty_registry_and_a_damaged_one_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let absent = |n: &str| Some(dir.path().join(n));
        let registry = load(&Files {
            recorded: absent("a"),
            desktop: absent("b"),
            desktop_shipped: absent("c"),
        })
        .unwrap();
        assert_eq!(registry, ClientRegistry::default());
        let recorded = |text: &str| Files {
            recorded: Some(write(dir.path(), "oauth.json", text)),
            ..Files::default()
        };
        let desktop = |text: &str| Files {
            desktop: Some(write(dir.path(), "desktop.toml", text)),
            ..Files::default()
        };
        for damaged in [
            recorded("{ not json"),
            recorded("[]"),
            recorded(r#"{"registrations":[{"issuer":"google"}]}"#),
            recorded(r#"{"registrations":[{"client_id":"x"}]}"#),
        ] {
            let error = load(&damaged).unwrap_err().to_string();
            assert!(error.contains("unreadable"), "{error}");
        }
        for damaged in [
            desktop("[[client"),
            desktop("[[client]]\nchannel = \"stable\"\nclient_id = \"x\"\n"),
            desktop(&DESKTOP.repeat(2)),
        ] {
            let error = load(&damaged).unwrap_err().to_string();
            assert!(error.contains("unreadable"), "{error}");
        }
    }

    #[test]
    fn microsofts_mail_sign_in_is_the_organizations_tenant_and_other_issuers_are_refused() {
        let ms = endpoints(&entry(Issuer::Microsoft, "x", None)).unwrap();
        assert!(ms.authorize.as_str().contains("/organizations/"), "{ms:?}");
        assert!(ms.token.as_str().contains("/organizations/"), "{ms:?}");
        let google = endpoints(&entry(Issuer::Google, "x", None)).unwrap();
        assert_eq!(google.token.as_str(), "https://oauth2.googleapis.com/token");
        assert!(endpoints(&entry(Issuer::Dropbox, "x", None)).is_err());
    }

    #[test]
    fn remember_replaces_per_issuer_and_leaves_no_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mailo").join("oauth.json");
        let put = |issuer, id: &str, secret| {
            remember(Some(&path), &entry(issuer, id, secret)).unwrap();
        };
        put(Issuer::Google, "first", Some("GOCSPX-x"));
        put(Issuer::Microsoft, "ms", None);
        put(Issuer::Google, "second", None);
        let registry = load(&Files {
            recorded: Some(path.clone()),
            ..Files::default()
        })
        .unwrap();
        assert_eq!(
            client(&registry, Issuer::Google),
            Some(&entry(Issuer::Google, "second", None))
        );
        assert_eq!(id(&registry, Issuer::Microsoft).as_deref(), Some("ms"));
        let folder = std::fs::read_dir(path.parent().unwrap()).unwrap();
        assert_eq!(folder.count(), 1);
        let x = entry(Issuer::Google, "x", None);
        assert_eq!(remember(None, &x).unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "mode is {mode:o}");
        }
    }
}
