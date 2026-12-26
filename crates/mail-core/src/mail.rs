//! The one handle on mailo's logic: [`Mail`].
//!
//! A front-end builds a `Mail` once, at its edge, from the pieces only it can choose: the store it
//! opened, the runtime it owns, the environment it was started with, the OAuth clients it signs in
//! as ([`OAuthClients`]), and (in a test) a clock. Everything this crate does that touches a server, the keyring or
//! the environment is then a method on it, grouped by what it is for:
//!
//! - [`Mail::accounts`]: adding, listing and removing accounts;
//! - [`Mail::sync`]: passes, watching, fetching a body or an attachment, a folder, a server search;
//! - [`Mail::contacts`]: the address book commands;
//! - [`Mail::rules`]: pushing rules and the vacation reply to a server;
//! - [`Mail::crypto`]: finding other people's keys;
//! - [`Mail::discover`]: finding an address's servers.
//!
//! Every operation that waits on a network is `async`. This crate starts no runtime: the
//! front-end awaits the call on the one it owns, and the [`Handle`] it gave `Mail` is where the
//! secret store keeps its connection.

use crate::environment::Environment;
use crate::error::Logged;
pub use mail_net::time::Clock;

use jiff::Timestamp;
use mail_auth::{ClientRegistry, Vault};
use mail_domain::providers::Providers;
use mail_store::Store;
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Where a [`Mail`]'s OAuth clients come from: chosen by the front-end at its edge, never by this
/// crate.
///
/// A handle starts with none at hand ([`OAuthClients::default`]): every OAuth sign-in it starts
/// stops at "needs a client id", and nothing reaches an issuer. The program hands it
/// [`OAuthClients::here`], this installation's; a test hands it the clients it means to have
/// (`mail_auth::testing::fake_clients`), or none on purpose.
#[derive(Debug, Clone)]
pub enum OAuthClients {
    /// Exactly these.
    Given(ClientRegistry),
    /// Read from `files` at each use, so a client a sign-in records is the next sign-in's and
    /// the next renewal's; and `added`, the ones the person's own providers name.
    Files {
        files: mail_auth::clients::Files,
        added: Vec<mail_auth::OAuthClient>,
    },
}

impl Default for OAuthClients {
    /// None at hand.
    fn default() -> Self {
        OAuthClients::Given(ClientRegistry::default())
    }
}

impl OAuthClients {
    /// This installation's (`mail_auth::clients`), the bardo desktop's taken over the first
    /// time. For the program's edge alone: a test that called it would sign in as mailo with
    /// whatever the machine it runs on has set up.
    pub fn here(providers: &Providers) -> Self {
        let files = mail_auth::clients::Files::here();
        // Nothing is lost by a failure: the clients are read from where they are until an import
        // has been made, and it is tried again at the next start.
        if let Err(why) = mail_auth::clients::import(&files) {
            log::warn!("the desktop's OAuth clients could not be taken over: {why}");
        }
        OAuthClients::Files {
            files,
            added: mail_auth::clients::added(providers),
        }
    }

    /// The registry now. One that cannot be read is an error, never read as empty (that would
    /// report a configured client as missing).
    pub fn load(&self) -> Result<ClientRegistry, crate::CoreError> {
        match self {
            OAuthClients::Given(clients) => Ok(clients.clone()),
            OAuthClients::Files { files, added } => {
                Ok(mail_auth::clients::load(files)?.with(added))
            }
        }
    }

    /// Whether these clients can sign a personal Microsoft account in
    /// (`mail_auth::clients::personal_microsoft_ready`).
    pub fn takes_personal_microsoft(&self) -> bool {
        mail_auth::clients::personal_microsoft_ready(&self.saved())
    }

    /// The same, for the places that sign in and can do without: a registry that cannot be read is
    /// logged and empty.
    pub fn saved(&self) -> ClientRegistry {
        self.load()
            .or_log_default("the recorded OAuth clients could not be read")
    }
}

/// The work an operation leaves going behind it: whose it is, and when it is to end.
///
/// Every task this crate starts beside what its caller waits for is started here, so the program
/// that stops, a window's client, tells each to end and waits for it. A command's process ends with
/// what it was asked, and with this.
#[derive(Debug, Clone, Default)]
pub struct Background {
    /// The tasks still going.
    pub tracker: TaskTracker,
    /// Tells them to end.
    pub stop: CancellationToken,
}

impl Background {
    /// Start `work` on `runtime`, handing it the token that tells it to end.
    pub(crate) fn start<F>(&self, runtime: &Handle, work: impl FnOnce(CancellationToken) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.tracker.spawn_on(work(self.stop.clone()), runtime);
    }
}

/// The store, the secrets, the environment, the OAuth clients, the clock and the runtime handle
/// that mailo's operations run over. See the module documentation.
#[derive(Clone)]
pub struct Mail {
    store: Arc<Store>,
    vault: Vault,
    environment: Environment,
    clients: OAuthClients,
    providers: Arc<Providers>,
    clock: Clock,
    runtime: Handle,
    background: Background,
    junk: mail_logic::junk::Policy,
    /// Where the person's syncing choices are kept ([`crate::offline`]); none, in a test, means
    /// every account at the defaults.
    config: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for Mail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mail").finish_non_exhaustive()
    }
}

impl Mail {
    /// A handle over `store`, with `runtime` as the one the application owns. The vault is the
    /// platform's keyring under the service `mailo`, the environment is empty, no OAuth client is at hand and the clock is the
    /// wall's; change any with the `with_` methods. The junk filter judges nothing until
    /// [`Mail::with_junk`] gives it the person's settings.
    pub fn new(store: Arc<Store>, runtime: Handle) -> Self {
        Self {
            store,
            vault: Vault::default(),
            environment: Environment::default(),
            clients: OAuthClients::default(),
            providers: Arc::default(),
            clock: Clock::system(),
            runtime,
            background: Background::default(),
            junk: mail_logic::junk::Policy::default(),
            config: None,
        }
    }

    /// With the junk filter behaving as `junk` says: the window's setting.
    #[must_use]
    pub fn with_junk(mut self, junk: mail_logic::junk::Policy) -> Self {
        self.junk = junk;
        self
    }

    /// With the person's syncing choices read from `offline.json` under `config`: the program's
    /// config directory, which the edge knows and nothing below it asks for.
    #[must_use]
    pub fn with_config(mut self, config: Option<std::path::PathBuf>) -> Self {
        self.config = config;
        self
    }

    /// Where the person's syncing choices are kept, when the program said.
    pub fn config_dir(&self) -> Option<&std::path::Path> {
        self.config.as_deref()
    }

    /// The settings the accounts are read with, as they are on disk now.
    pub fn settings(&self) -> mail_logic::accounts::Settings {
        crate::gather::settings(self.config.as_deref(), self.junk)
    }

    /// Every account as a value, read now ([`crate::gather::accounts`]).
    pub async fn roster(&self) -> Result<mail_logic::accounts::Accounts, crate::CoreError> {
        crate::gather::accounts(&self.store, &self.settings()).await
    }

    /// How the junk filter behaves on what a sync brings.
    pub fn junk(&self) -> mail_logic::junk::Policy {
        self.junk
    }

    /// With the environment the program was started with.
    #[must_use]
    pub fn with_environment(mut self, environment: Environment) -> Self {
        self.environment = environment;
        self
    }

    /// With exactly these OAuth clients: a test's, or a caller's that has them in hand.
    #[must_use]
    pub fn with_clients(mut self, clients: ClientRegistry) -> Self {
        self.clients = OAuthClients::Given(clients);
        self
    }

    /// With the OAuth clients from `clients`: the program's ([`OAuthClients::here`]).
    #[must_use]
    pub fn with_oauth_clients(mut self, clients: OAuthClients) -> Self {
        self.clients = clients;
        self
    }

    /// With the providers a person's own file adds, beside the built-in ones.
    #[must_use]
    pub fn with_providers(mut self, providers: Arc<Providers>) -> Self {
        self.providers = providers;
        self
    }

    /// With what is left going behind an operation belonging to `background`: a client's own.
    #[must_use]
    pub fn with_background(mut self, background: Background) -> Self {
        self.background = background;
        self
    }

    /// What is left going behind an operation.
    pub(crate) fn background(&self) -> &Background {
        &self.background
    }

    /// With another clock.
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// With another vault, in place of the platform's under the service `mailo`: a Profile's own
    /// (`Vault::new` with `Profile::signing_service`), or a test's.
    #[must_use]
    pub fn with_vault(mut self, vault: Vault) -> Self {
        self.vault = vault;
        self
    }

    /// The store.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// Where mailo keeps its secrets: an account's passwords and tokens, and the OpenPGP and
    /// S/MIME keys, which are mailo's own and not an account's.
    pub fn vault(&self) -> Vault {
        self.vault.clone()
    }

    /// What the program was started with.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// The runtime the application owns.
    pub fn runtime(&self) -> &Handle {
        &self.runtime
    }

    /// This handle's clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Now, by this handle's clock.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// The OAuth clients this handle was given, as a registry now. A registry that cannot be read
    /// is an error.
    pub fn clients(&self) -> Result<ClientRegistry, crate::CoreError> {
        self.clients.load()
    }

    /// The same, for the places that sign in and can do without: a registry that cannot be read is
    /// logged and empty.
    pub fn saved_clients(&self) -> ClientRegistry {
        self.clients.saved()
    }

    /// The OAuth clients this handle was given, as they were given: read again each time asked.
    pub fn oauth_clients(&self) -> &OAuthClients {
        &self.clients
    }

    /// Every provider an address can be at, the person's own included.
    pub fn providers(&self) -> &Arc<Providers> {
        &self.providers
    }

    /// Adding, listing and removing accounts.
    pub fn accounts(&self) -> AccountOps<'_> {
        AccountOps(self)
    }

    /// Passes, watching, and fetching on demand.
    pub fn sync(&self) -> SyncOps<'_> {
        SyncOps(self)
    }

    /// The address book commands.
    pub fn contacts(&self) -> ContactOps<'_> {
        ContactOps(self)
    }

    /// Rules and the vacation reply, on a server.
    pub fn rules(&self) -> RuleOps<'_> {
        RuleOps(self)
    }

    /// Other people's keys.
    pub fn crypto(&self) -> CryptoOps<'_> {
        CryptoOps(self)
    }
}

/// [`Mail::accounts`]. The methods are in [`crate::account`].
#[derive(Debug, Clone, Copy)]
pub struct AccountOps<'a>(pub(crate) &'a Mail);

/// [`Mail::sync`]. The methods are in [`crate::sync`].
#[derive(Debug, Clone, Copy)]
pub struct SyncOps<'a>(pub(crate) &'a Mail);

/// [`Mail::contacts`]. The methods are in [`crate::contacts`].
#[derive(Debug, Clone, Copy)]
pub struct ContactOps<'a>(pub(crate) &'a Mail);

/// [`Mail::rules`]. The methods are in [`crate::rules::server`].
#[derive(Debug, Clone, Copy)]
pub struct RuleOps<'a>(pub(crate) &'a Mail);

/// [`Mail::crypto`]. The methods are in [`crate::pgp`].
#[derive(Debug, Clone, Copy)]
pub struct CryptoOps<'a>(pub(crate) &'a Mail);

#[cfg(test)]
mod tests {
    use super::*;

    /// A handle over a store in a temporary folder, which lives as long as the folder does.
    async fn handle() -> (Mail, tempfile::TempDir) {
        let (folder, store) = mail_store::testing::open().await;
        let mail = Mail::new(Arc::new(store), Handle::current()).with_vault(Vault::in_memory());
        (mail, folder)
    }

    #[tokio::test]
    async fn the_clock_is_the_handles_own() {
        let (mail, _folder) = handle().await;
        tokio::time::pause();
        let noon = jiff::civil::date(2026, 1, 2)
            .at(12, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        let clock = Clock::at(noon);
        let mail = mail.with_clock(clock.clone());
        assert_eq!(mail.now(), noon);
        clock
            .advance(std::time::Duration::from_secs(3 * 3600))
            .await;
        assert_eq!(mail.now(), noon + jiff::SignedDuration::from_hours(3));
    }

    /// The client of one provider a person added.
    fn fake_added() -> Vec<mail_auth::clients::OAuthClient> {
        let row = r#"
            [[provider]]
            id = "home"
            name = "Home Server"
            addresses = ["home.example"]
            imap = { host = "imap.home.example", port = 993, tls = "implicit" }
            smtp = { host = "smtp.home.example", port = 465, tls = "implicit" }
            [provider.oauth]
            authorize = "https://login.home.example/authorize"
            token = "https://login.home.example/token"
            userinfo = "https://login.home.example/userinfo"
            scopes = ["mail"]
            client_id = "mailo-at-home"
        "#;
        mail_auth::clients::added(&Providers::with(row).unwrap())
    }

    #[tokio::test]
    async fn a_handle_has_the_oauth_clients_it_is_handed_and_none_until_it_is() {
        let (mail, _folder) = handle().await;
        // Nothing handed: no client at hand, whatever this machine has set up.
        let none = ClientRegistry::default();
        assert_eq!(mail.clients().unwrap(), none);
        assert_eq!(mail.saved_clients(), none);
        let fake = mail_auth::testing::fake_clients();
        let given = mail.clone().with_clients(fake.clone());
        assert_eq!(given.clients().unwrap(), fake);
        assert_eq!(given.saved_clients(), fake);
        // Files are read at each use, and a file that is not there is empty.
        let dir = tempfile::tempdir().unwrap();
        let files = mail.with_oauth_clients(OAuthClients::Files {
            files: mail_auth::clients::Files {
                recorded: Some(dir.path().join("oauth.json")),
                ..mail_auth::clients::Files::default()
            },
            added: fake_added(),
        });
        // The providers a person added bring their own, whatever the files hold.
        let home = &fake_added()[0];
        assert_eq!(
            files.clients().unwrap(),
            mail_auth::clients::registry_of(vec![home.clone()])
        );
    }
}
