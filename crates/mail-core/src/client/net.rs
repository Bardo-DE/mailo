//! What the client asks of servers for a caller: a folder fetched now, a body, a key looked up, an
//! account added. Each is `async` and runs as a task of the client's runtime, so a caller awaits
//! it from any executor, a window's included. A caller that stops waiting leaves the work to
//! finish, except a sign-in in the browser, which it ends ([`Net::authorize`], [`Net::sign_in`]).
//!
//! How servers are reached is the program's to say ([`Reach`], [`Client::reach`]): its environment,
//! its OAuth clients, its keyring and its runtime. A client never told reaches them with none of
//! those: no keyring, so nothing signs in, which is what a test wants of a call it did not fake.

use crate::account::{Added, Credentials, Removed};
use crate::client::{CallError, Client};
use crate::mail::{Background, Clock};
use crate::sync::report::PassEnd;
use crate::{Environment, Mail, Pushed, Searched};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{MessageId, PgpKey, Retry, Section};
use mail_logic::account::{RemoveError, Setup};
use mail_logic::accounts::Configured;
use mail_logic::password::Password;
use mail_store::Store;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// How a client reaches servers: the [`Mail`] the program makes over a store, with what it was
/// started with.
#[derive(Clone)]
pub struct Reach(Arc<dyn Fn(Arc<Store>) -> Mail + Send + Sync>);

impl Reach {
    pub fn new(mail: impl Fn(Arc<Store>) -> Mail + Send + Sync + 'static) -> Reach {
        Reach(Arc::new(mail))
    }
}

impl std::fmt::Debug for Reach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reach")
    }
}

impl Client {
    /// Reach servers as `reach` says from now on. Only the first call counts.
    pub fn reach(&self, reach: Reach) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a second program is not a thing: the first one told stays"
        )]
        let _ = self.reached().set(reach);
    }

    /// What the client asks of servers.
    pub fn net(&self) -> Net<'_> {
        Net(self)
    }
}

/// What the client asks of servers ([`Client::net`]).
#[derive(Clone, Copy, Debug)]
pub struct Net<'a>(&'a Client);

/// Said once, by the first call made on a client never told how to reach servers.
static UNREACHED_SAID: std::sync::Once = std::sync::Once::new();

/// The [`Mail`] over `store`, as `reach` says, or with no keyring, on the client's `runtime`, when
/// nothing does.
///
/// A program always says ([`Client::reach`]), so a client that was not told is a program that
/// forgot to, and every sign-in it attempts will fail for want of a keyring: said once in the
/// log, and a debug build stops. A test, which wants exactly that of a call it did not fake, is
/// built with the `testing` feature and is neither.
fn mail_over(
    reach: Option<&Reach>,
    store: Arc<Store>,
    clock: Clock,
    runtime: &tokio::runtime::Handle,
) -> Mail {
    match reach {
        Some(reach) => (reach.0)(store).with_clock(clock),
        None => {
            UNREACHED_SAID.call_once(|| {
                log::warn!(
                    "a client that was not told how to reach servers was asked to: it has no keyring"
                );
            });
            #[cfg(not(feature = "testing"))]
            debug_assert!(
                false,
                "a client was asked to reach servers before the program said how (Client::reach)"
            );
            Mail::new(store, runtime.clone())
                .with_vault(mail_auth::Vault::unavailable())
                .with_clock(clock)
        }
    }
}

/// The clock of the client behind `client`, or the system's once it is gone.
fn clock_of(client: &crate::client::handle::WeakClient) -> Clock {
    client
        .upgrade()
        .map_or_else(Clock::system, |client| client.clock())
}

/// How long a [`Mail`] made for [`Net`] is reused. Making one reads `settings.toml` twice and
/// opens a keyring handle, and a caller asks for several in a row. What it holds from the
/// settings (the junk filter's policy) is only for a sync pass, which makes its own, so this is
/// the longest a change to them waits to be seen by the rest.
const MAIL_KEPT: jiff::SignedDuration = jiff::SignedDuration::from_secs(5);

impl crate::client::handle::Shared {
    /// The [`Mail`] over this client's store, as the program said to make it.
    pub(crate) fn mail(&self) -> Mail {
        // A client not yet told how to reach servers makes one each time, so it keeps nothing
        // that a later `Client::reach` would have to replace.
        if self.reach.get().is_none() {
            return mail_over(None, self.store_arc(), self.clock(), &self.runtime)
                .with_background(self.background());
        }
        let mut kept = self.mail.lock();
        let now = self.now();
        if let Some((made, mail)) = kept.as_ref()
            && now.duration_since(*made) < MAIL_KEPT
        {
            return mail.clone();
        }
        let mail = mail_over(
            self.reach.get(),
            self.store_arc(),
            self.clock(),
            &self.runtime,
        )
        .with_background(self.background());
        *kept = Some((now, mail.clone()));
        mail
    }

    /// What is left going behind an operation of this client's is one of its tasks: a stop ends it
    /// and waits for it.
    pub(crate) fn background(&self) -> Background {
        Background {
            tracker: self.tracker.clone(),
            stop: self.stop.clone(),
        }
    }

    /// Where the person's syncing choices are kept: the config directory of the [`Mail`] the
    /// program made, the one source every pass and every interval reads them from. `None` until
    /// the program has said how to reach servers.
    pub(crate) fn config_dir(&self) -> Option<std::path::PathBuf> {
        self.reach.get()?;
        self.mail().config_dir().map(std::path::Path::to_path_buf)
    }
}

impl Net<'_> {
    fn mail(&self) -> Mail {
        self.0.shared_mail()
    }

    /// Where secrets are kept, signing keys among them, as the program told the client.
    pub fn vault(&self) -> mail_auth::Vault {
        self.mail().vault()
    }

    /// The privacy relay's key or token, kept in the keyring: `None` while none is kept.
    pub async fn relay_key(&self) -> Result<Option<String>, String> {
        use mail_domain::signing::{SigningKeyRef, SigningSecret};
        self.0
            .on_runtime(async move |client| {
                let vault = client.shared_mail().vault();
                match vault.signing_key(&SigningKeyRef::privacy_relay()).await {
                    Ok(SigningSecret::Relay(key)) => Ok(Some(key).filter(|key| !key.is_empty())),
                    Ok(_) => Ok(None),
                    Err(why) => match mail_auth::SecretTrouble::of_vault(&why) {
                        mail_auth::SecretTrouble::Absent => Ok(None),
                        mail_auth::SecretTrouble::Unreachable(said) => Err(said.to_owned()),
                    },
                }
            })
            .await
    }

    /// Keep `key` as the privacy relay's, in the keyring; an empty one forgets it.
    pub async fn set_relay_key(&self, key: &str) -> Result<(), String> {
        use mail_domain::signing::{SigningKeyRef, SigningSecret};
        let key = key.trim().to_owned();
        self.0
            .on_runtime(async move |client| {
                let vault = client.shared_mail().vault();
                let at = SigningKeyRef::privacy_relay();
                let done = if key.is_empty() {
                    vault.delete_signing_key(&at).await
                } else {
                    vault.set_signing_key(&at, &SigningSecret::Relay(key)).await
                };
                done.map_err(|why| why.to_string())
            })
            .await
    }

    /// What the program was started with.
    pub fn environment(&self) -> Environment {
        self.mail().environment().clone()
    }

    /// The provider icons not yet kept in `dir`, for the program this is.
    pub fn missing_provider_icons(
        &self,
        dir: &std::path::Path,
    ) -> Vec<mail_discover::provider::Provider> {
        crate::provider::icon::missing(dir, self.mail().environment().program)
    }

    /// Whether an OAuth client for `issuer` is at hand: one typed in the environment, or one of
    /// the program's.
    pub fn has_oauth_client(&self, issuer: &mail_domain::OAuthIssuer) -> bool {
        let mail = self.mail();
        crate::account::oauth_client(issuer, mail.environment(), &mail.oauth_clients().saved())
            .is_some()
    }

    /// Sign the account at `address` in, in the browser, for being added as `setup`, and hand back
    /// what it gave, handing `on_url` the address to open. Waits on the person. Dropping the
    /// future ends the sign-in and frees its listener.
    pub async fn authorize(
        &self,
        address: &str,
        setup: &Setup,
        on_url: Arc<dyn Fn(&str) + Send + Sync>,
        now: Timestamp,
    ) -> Result<mail_auth::Credential, String> {
        let Setup::Discovered(preset) = setup else {
            return Err("servers named by hand have no sign-in in the browser".to_owned());
        };
        let (preset, address) = (preset.clone(), address.to_owned());
        let gone = CancellationToken::new();
        let cancelled = gone.clone();
        let _ends_with_this_future = gone.drop_guard();
        self.0
            .on_runtime(async move |client| {
                let signing = async {
                    let mail = client.shared_mail();
                    let saved = mail.oauth_clients().saved();
                    let ask = crate::account::Asking {
                        saved: &saved,
                        environment: mail.environment(),
                        on_url: &*on_url,
                    };
                    // As it is added: an account already here keeps its plan, and is signed in
                    // for that.
                    let receive = crate::account::Receive::Usual;
                    let store = client.store();
                    crate::account::sign_in_first(store, &address, &preset, receive, ask, now)
                        .await
                        .map_err(|why| why.to_string())?
                        .ok_or_else(|| "no client id".to_owned())
                };
                tokio::select! {
                    signed = signing => signed,
                    // Nobody is left to read this: the future that asked is gone.
                    () = cancelled.cancelled() => Err("cancelled".to_owned()),
                }
            })
            .await
    }

    /// The runtime servers are reached on: the program's, which the client was handed.
    pub fn runtime(&self) -> tokio::runtime::Handle {
        self.0.runtime().clone()
    }

    /// The servers' passes, for fetching ([`crate::client::fetch::Seams::pass`]).
    pub fn pass(&self) -> crate::client::fetch::Pass {
        let reach = self.0.reached().get().cloned();
        let client = self.0.downgrade();
        let runtime = self.runtime();
        Arc::new(move |store, _now, account, hooks| {
            let mail = mail_over(reach.as_ref(), store, clock_of(&client), &runtime);
            let mail = match client.upgrade() {
                Some(client) => mail.with_background(client.background()),
                None => mail,
            };
            Box::pin(async move {
                mail.sync()
                    .run_due(std::slice::from_ref(&account), hooks)
                    .await
                    .map_err(|e| e.to_string())
            })
        })
    }

    /// The servers' watches, for fetching ([`crate::client::fetch::Seams::listen`]).
    pub fn listen(&self) -> crate::client::fetch::Listen {
        let reach = self.0.reached().get().cloned();
        let client = self.0.downgrade();
        let runtime = self.runtime();
        Arc::new(move |store, account, stop, hold, heard| {
            let mail = mail_over(reach.as_ref(), store, clock_of(&client), &runtime);
            Box::pin(async move {
                mail.sync()
                    .listen(account, stop, Some(hold), crate::sync::live::GRACE, &*heard)
                    .await
            })
        })
    }

    /// Fetch one folder now: one no pass fetches, opened.
    pub async fn folder_now(&self, account: AccountId, path: &str) -> Result<PassEnd, CallError> {
        let path = path.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                mail.sync()
                    .folder_now(account, &path, client.wanted().clone())
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// Download one message's body. The message is claimed until the download ends, so a body
    /// pass that runs meanwhile leaves it to this ([`crate::wanted::Wanted::claim`]).
    pub async fn fetch_body(&self, message: MessageId) -> Result<(), (Retry, String)> {
        self.0
            .on_runtime(async move |client| {
                let _claim = client.wanted().claim(message);
                let mail = client.shared_mail();
                mail.sync().fetch_body(message).await
            })
            .await
    }

    /// [`Net::fetch_body`] where `message` is held by its headers, before it is answered.
    pub async fn ensure_body(&self, message: MessageId) -> Result<(), (Retry, String)> {
        self.0
            .on_runtime(async move |client| {
                let _claim = client.wanted().claim(message);
                let mail = client.shared_mail();
                mail.sync().ensure_body(message).await
            })
            .await
    }

    /// [`Net::ensure_body`], and the files left on the server that a forward of `message` can
    /// carry (`SyncOps::ensure_to_forward`).
    pub async fn ensure_to_forward(&self, message: MessageId) -> Result<(), (Retry, String)> {
        self.0
            .on_runtime(async move |client| {
                let _claim = client.wanted().claim(message);
                let mail = client.shared_mail();
                mail.sync().ensure_to_forward(message).await
            })
            .await
    }

    /// Download one attachment left on the server.
    pub async fn fetch_part(&self, message: MessageId, section: &Section) -> Result<(), CallError> {
        let section = section.clone();
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                mail.sync()
                    .fetch_part(message, &section)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// Send what an account has queued to go up (an import's messages).
    pub async fn drain(&self, account: AccountId) -> Result<crate::runtime::SyncReport, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                mail.sync().drain(account).await.map_err(CallError::from)
            })
            .await
    }

    /// Put an account's rules on its server, never over a script someone else made.
    pub async fn push_rules(&self, account: Configured) -> Result<Pushed, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                mail.rules()
                    .push(&account, mail_proto::sieve::Takeover::Refuse)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// Set an account's kept vacation reply where its JMAP or Graph server keeps one.
    pub async fn put_away(&self, account: Configured) -> crate::client::saved::PushDone {
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                crate::client::saved::PushDone::from(mail.rules().put_away(&account).await)
            })
            .await
    }

    /// How much of an account's storage its server says is used.
    pub async fn quota(
        &self,
        account: AccountId,
    ) -> Result<Option<mail_proto::Storage>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                mail.sync().quota(account).await.map_err(CallError::from)
            })
            .await
    }

    /// `crate::pgp::find_address`: what `address`'s domain publishes, keeping nothing.
    pub async fn find_key(
        &self,
        address: &str,
        now: Timestamp,
    ) -> Result<Option<PgpKey>, crate::client::protect::PgpError> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |_| {
                crate::pgp::find_address(&address, now)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// Ask `address`'s domain for its key (Web Key Directory), keeping what it gives.
    pub async fn lookup_key(
        &self,
        address: &str,
        now: Timestamp,
    ) -> Result<Option<PgpKey>, crate::client::protect::PgpError> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::pgp::lookup_address(client.store(), &address, now)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// Search one account's server for `input`.
    pub async fn search_server(
        &self,
        account: AccountId,
        input: &str,
    ) -> Result<Searched, CallError> {
        let input = input.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                crate::server_search::search(&mail, account, &input)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// Leave a mailing list the way `found` says.
    pub async fn unsubscribe(
        &self,
        found: &mail_logic::unsubscribe::Found,
        http: &reqwest::Client,
        now: Timestamp,
    ) -> Result<mail_logic::unsubscribe::Outcome, CallError> {
        let (found, http) = (found.clone(), http.clone());
        self.0
            .on_runtime(async move |client| {
                crate::unsubscribe::perform(client.store(), &found, &http, now)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// Every provider an address can be at, the person's own included.
    pub fn providers(&self) -> std::sync::Arc<mail_domain::providers::Providers> {
        self.mail().providers().clone()
    }

    /// Find how `address`'s provider is reached.
    pub async fn discover(
        &self,
        address: &str,
        now: Timestamp,
    ) -> Result<mail_discover::Found, mail_discover::Failed> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                crate::discover::search(&address, mail.providers(), mail.oauth_clients(), now).await
            })
            .await
    }

    /// Follow a JMAP session `url`, without a credential.
    pub async fn find_jmap(&self, url: &str) -> Result<String, CallError> {
        let url = url.to_owned();
        self.0
            .on_runtime(async move |_| {
                crate::discover::find_jmap(&url)
                    .await
                    .map_err(CallError::from)
            })
            .await
    }

    /// Add an account, or set up again one already here. A password its server refuses is an error,
    /// and an account that is new is then not kept.
    pub async fn add_with_password(
        &self,
        address: &str,
        manual: Option<&Setup>,
        microsoft: bool,
        graph: bool,
        now: Timestamp,
        proof: Proof,
    ) -> Result<Added, CallError> {
        let (address, manual) = (address.to_owned(), manual.cloned());
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                let (saved, secrets) = (mail.oauth_clients().saved(), mail.vault());
                let adding = async {
                    let before = mail.accounts().before(&address).await?;
                    let added = crate::account::add_with_password(
                        client.store(),
                        &address,
                        manual.as_ref(),
                        microsoft,
                        graph,
                        now,
                        proof.of(&saved, &secrets, mail.environment()),
                    )
                    .await?;
                    mail.accounts().tried(added, before, now).await
                };
                adding.await.map_err(CallError::from)
            })
            .await
    }

    /// Move a Microsoft account onto Graph.
    pub async fn switch_to_graph(
        &self,
        account: AccountId,
        now: Timestamp,
        proof: Proof,
    ) -> Result<Added, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                let (saved, secrets) = (mail.oauth_clients().saved(), mail.vault());
                crate::account::switch_to_graph(
                    client.store(),
                    account,
                    now,
                    proof.of(&saved, &secrets, mail.environment()),
                )
                .await
                .map_err(CallError::from)
            })
            .await
    }

    /// Remove an account and what it kept here, and its secrets.
    pub async fn remove_account(&self, account: AccountId) -> Result<Removed, RemoveError> {
        self.0
            .on_runtime(async move |client| {
                let secrets = client.shared_mail().vault();
                crate::account::remove(client.store(), &secrets, account).await
            })
            .await
    }
}

/// What an add of an account is given to sign it in with: the password it was typed, or the
/// credential a browser sign-in already made. The client adds what only it has, the keyring and the
/// OAuth clients.
pub struct Proof {
    /// The password for a password account. `None`, or an empty one, is no password.
    pub password: Option<Password>,
    /// Handed the address to open when the account signs in in a browser, before the sign-in
    /// waits for it. Called from the client's task.
    pub on_url: Arc<dyn Fn(&str) + Send + Sync>,
    /// The credential a sign-in already obtained, for an account that signs in in a browser.
    /// `None` signs in here.
    pub signed: Option<mail_auth::Credential>,
}

impl Proof {
    fn of<'a>(
        &'a self,
        saved: &'a crate::ClientRegistry,
        secrets: &'a mail_auth::Vault,
        environment: &'a Environment,
    ) -> Credentials<'a> {
        Credentials {
            password: self.password.as_ref(),
            saved,
            secrets,
            environment,
            on_url: &*self.on_url,
            signed: self.signed.as_ref(),
        }
    }
}

impl std::fmt::Debug for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proof").finish_non_exhaustive()
    }
}

/// Open a page in the person's browser.
pub type Browse = dyn Fn(&str) -> std::io::Result<()> + Send + Sync;

/// Told the account a sign-in was kept for.
pub type Kept = dyn Fn(&AccountId) + Send + Sync;

/// What a sign-in in the browser is given: [`crate::account::Direct`] but the store, which is
/// the client's.
#[derive(Clone)]
pub struct SignIn {
    pub browse: Arc<Browse>,
    pub wait: std::time::Duration,
    pub now: Timestamp,
    /// Called once the sign-in is kept, from the task that keeps it: that goes on when the
    /// caller has stopped waiting.
    pub kept: Arc<Kept>,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn").finish_non_exhaustive()
    }
}

impl Net<'_> {
    /// Add an account by signing in to `issuer` in the browser. Dropping the future while the
    /// browser is waited for ends the sign-in and frees its listener; what a sign-in that came
    /// back is writing is finished all the same.
    pub async fn sign_in(
        &self,
        issuer: mail_domain::OAuthIssuer,
        mode: mail_logic::account::Mode,
        given: SignIn,
    ) -> Result<Added, crate::account::direct::SignInError> {
        let gone = CancellationToken::new();
        let cancelled = gone.clone();
        let _ends_with_this_future = gone.drop_guard();
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                let (saved, secrets) = (mail.oauth_clients().saved(), mail.vault());
                let SignIn {
                    browse,
                    wait,
                    now,
                    kept,
                } = given;
                let added = crate::account::sign_in_with(
                    issuer,
                    mode,
                    crate::account::Direct {
                        store: client.store(),
                        secrets: &secrets,
                        saved: &saved,
                        environment: mail.environment(),
                        browse: &*browse,
                        providers: mail.providers(),
                        wait,
                        now,
                    },
                    async move { cancelled.cancelled().await },
                )
                .await;
                if let Ok(added) = &added {
                    kept(&added.account);
                }
                added
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_client_never_told_how_to_reach_servers_says_so() {
        let (_folder, store) = mail_store::testing::open().await;
        let client = Client::open(
            Arc::new(store),
            crate::client::ClientConfig::new(tokio::runtime::Handle::current()),
        );
        let _ = client.net().vault();
        assert!(UNREACHED_SAID.is_completed());
    }

    /// The fetcher's accounts and a pass's accounts are read with the same choices: the config
    /// directory is the one the program's `Mail` was made with, and none until it says.
    #[tokio::test]
    async fn the_config_directory_is_the_one_the_program_made_its_mail_with() {
        let (_folder, store) = mail_store::testing::open().await;
        let handle = tokio::runtime::Handle::current();
        let client = Client::open(
            Arc::new(store),
            crate::client::ClientConfig::new(handle.clone()),
        );
        assert_eq!(client.config_dir(), None, "not reached yet");

        let dir = std::path::PathBuf::from("/nowhere/mailo-config");
        let given = dir.clone();
        client.reach(Reach::new(move |store| {
            Mail::new(store, handle.clone()).with_config(Some(given.clone()))
        }));
        assert_eq!(client.config_dir(), Some(dir));
    }
}
