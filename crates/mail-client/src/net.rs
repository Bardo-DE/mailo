//! What the client asks of servers for a caller: a folder fetched now, a body, a key looked up, an
//! account added. Each waits on the program's runtime, so a caller makes it from a thread that may
//! wait (a blocking task), never from the runtime's own.
//!
//! How servers are reached is the program's to say ([`Reach`], [`Client::reach`]): its environment,
//! its OAuth clients, its keyring and its runtime. A client never told reaches them with none of
//! those: no keyring, so nothing signs in, which is what a test wants of a call it did not fake.

use crate::{CallError, Client};
use jiff::Timestamp;
use mail_core::account::{Added, Credentials, Removed};
use mail_core::mail::Clock;
use mail_core::sync::report::PassEnd;
use mail_core::{Environment, Mail, Pushed, Searched};
use mail_domain::AccountId;
use mail_domain::{MessageId, PgpKey, Retry, Section};
use mail_logic::account::{RemoveError, Setup};
use mail_logic::accounts::Configured;
use mail_store::SqliteStore;
use std::future::Future;
use std::sync::Arc;

/// How a client reaches servers: the [`Mail`] the program makes over a store, with what it was
/// started with.
#[derive(Clone)]
pub struct Reach(Arc<dyn Fn(Arc<SqliteStore>) -> Mail + Send + Sync>);

impl Reach {
    pub fn new(mail: impl Fn(Arc<SqliteStore>) -> Mail + Send + Sync + 'static) -> Reach {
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
    store: Arc<SqliteStore>,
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
                .with_vault(mail_secrets::Vault::unavailable())
                .with_clock(clock)
        }
    }
}

/// The clock of the client behind `client`, or the system's once it is gone.
fn clock_of(client: &crate::client::WeakClient) -> Clock {
    client
        .upgrade()
        .map_or_else(Clock::system, |client| client.clock())
}

/// How long a [`Mail`] made for [`Net`] is reused. Making one reads `settings.toml` twice and
/// opens a keyring handle, and a caller asks for several in a row. What it holds from the
/// settings (the junk filter's policy) is only for a sync pass, which makes its own, so this is
/// the longest a change to them waits to be seen by the rest.
const MAIL_KEPT: jiff::SignedDuration = jiff::SignedDuration::from_secs(5);

impl crate::client::Shared {
    /// The [`Mail`] over this client's store, as the program said to make it.
    pub(crate) fn mail(&self) -> Mail {
        // A client not yet told how to reach servers makes one each time, so it keeps nothing
        // that a later `Client::reach` would have to replace.
        if self.reach.get().is_none() {
            return mail_over(None, self.store_arc(), self.clock(), &self.runtime);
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
        );
        *kept = Some((now, mail.clone()));
        mail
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

    /// Every account as a value, read now with the person's syncing choices as the program told
    /// the client where to find them.
    pub fn roster(&self) -> Result<mail_logic::accounts::Accounts, CallError> {
        self.mail().roster().map_err(CallError::from)
    }

    /// Where secrets are kept, signing keys among them, as the program told the client.
    pub fn vault(&self) -> mail_secrets::Vault {
        self.mail().vault()
    }

    /// The privacy relay's key or token, kept in the keyring: `None` while none is kept. Blocks on
    /// the keyring, so a caller reads it off the thread that draws.
    pub fn relay_key(&self) -> Result<Option<String>, String> {
        use mail_domain::signing::{SigningKeyRef, SigningSecret};
        match self.vault().signing_key(&SigningKeyRef::privacy_relay()) {
            Ok(SigningSecret::Relay(key)) => Ok(Some(key).filter(|key| !key.is_empty())),
            Ok(_) => Ok(None),
            Err(why) => match mail_secrets::SecretTrouble::of_vault(&why) {
                mail_secrets::SecretTrouble::Absent => Ok(None),
                mail_secrets::SecretTrouble::Unreachable(said) => Err(said.to_owned()),
            },
        }
    }

    /// Keep `key` as the privacy relay's, in the keyring; an empty one forgets it. Blocks.
    pub fn set_relay_key(&self, key: &str) -> Result<(), String> {
        use mail_domain::signing::{SigningKeyRef, SigningSecret};
        let at = SigningKeyRef::privacy_relay();
        let key = key.trim();
        let done = if key.is_empty() {
            self.vault().delete_signing_key(&at)
        } else {
            self.vault()
                .set_signing_key(&at, &SigningSecret::Relay(key.to_owned()))
        };
        done.map_err(|why| why.to_string())
    }

    /// What the program was started with.
    pub fn environment(&self) -> Environment {
        self.mail().environment().clone()
    }

    /// The provider icons not yet kept in `dir`, for the program this is.
    pub fn missing_provider_icons(
        &self,
        dir: &std::path::Path,
    ) -> Vec<mail_accounts::provider::Provider> {
        mail_core::provider::icon::missing(dir, self.mail().environment().program)
    }

    /// Whether an OAuth client for `issuer` is at hand: one typed in the environment, or one of
    /// the program's.
    pub fn has_oauth_client(&self, issuer: account_provider::Issuer) -> bool {
        let mail = self.mail();
        mail_core::account::oauth_client(issuer, mail.environment(), &mail.oauth_clients().saved())
            .is_some()
    }

    /// Sign in to `issuer` in the browser and hand back what it gave, handing `on_url` the address
    /// to open. Waits on the person, so it runs on a thread of its own ([`Net::on_thread`]).
    pub async fn authorize(
        &self,
        issuer: account_provider::Issuer,
        scopes: &[String],
        on_url: &dyn Fn(&str),
        now: Timestamp,
    ) -> Result<account_core::Credential, String> {
        let mail = self.mail();
        let saved = mail.oauth_clients().saved();
        let client = mail_core::account::oauth_client(issuer, mail.environment(), &saved)
            .ok_or_else(|| "no client id".to_owned())?;
        mail_core::account::authorize(&client, scopes, on_url, now)
            .await
            .map_err(|why| why.to_string())
    }

    /// The runtime servers are reached on: the program's, which the client was handed.
    pub fn runtime(&self) -> tokio::runtime::Handle {
        self.0.runtime().clone()
    }

    /// Run the future `work` makes on a thread of its own, waiting on [`Net::runtime`] there, and
    /// wait for its output: for work that borrows something not `Send` (a sign-in's browser
    /// callback) across a wait, so cannot be a task. `None` when the thread could not start or
    /// ended without an answer.
    pub async fn on_thread<T, F>(
        &self,
        name: &str,
        work: impl FnOnce() -> F + Send + 'static,
    ) -> Option<T>
    where
        F: Future<Output = T>,
        T: Send + 'static,
    {
        let runtime = self.runtime();
        let (done, answer) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the future that asked may have been dropped; then nobody is left to tell"
                )]
                let _ = done.send(runtime.block_on(work()));
            })
            .inspect_err(|why| log::warn!("the thread {name} could not be started: {why}"))
            // A thread that could not start is an answer that never comes, and said above.
            .ok()?;
        // A sender dropped without a send is a thread that panicked.
        answer.await.ok()
    }

    fn wait<T>(mail: &Mail, work: impl Future<Output = T>) -> T {
        mail.runtime().block_on(work)
    }

    /// The servers' passes, for fetching ([`crate::fetch::Seams::pass`]).
    pub fn pass(&self) -> crate::fetch::Pass {
        let reach = self.0.reached().get().cloned();
        let client = self.0.downgrade();
        let runtime = self.runtime();
        Arc::new(move |store, _now, account, hooks| {
            let mail = mail_over(reach.as_ref(), store, clock_of(&client), &runtime);
            Self::wait(&mail, mail.sync().run_due(&[account], hooks)).map_err(|e| e.to_string())
        })
    }

    /// The servers' watches, for fetching ([`crate::fetch::Seams::listen`]).
    pub fn listen(&self) -> crate::fetch::Listen {
        let reach = self.0.reached().get().cloned();
        let client = self.0.downgrade();
        let runtime = self.runtime();
        Arc::new(move |store, account, stop, hold, heard| {
            let mail = mail_over(reach.as_ref(), store, clock_of(&client), &runtime);
            Self::wait(
                &mail,
                mail.sync().listen(
                    account,
                    stop,
                    Some(hold),
                    mail_core::sync::live::GRACE,
                    heard,
                ),
            )
        })
    }

    /// Fetch one folder now: one no pass fetches, opened.
    pub fn folder_now(&self, account: AccountId, path: &str) -> Result<PassEnd, CallError> {
        let mail = self.mail();
        Self::wait(
            &mail,
            mail.sync()
                .folder_now(account, path, self.0.wanted().clone()),
        )
        .map_err(CallError::from)
    }

    /// Download one message's body.
    pub fn fetch_body(&self, message: MessageId) -> Result<(), (Retry, String)> {
        let mail = self.mail();
        Self::wait(&mail, mail.sync().fetch_body(message))
    }

    /// Download one attachment left on the server.
    pub fn fetch_part(&self, message: MessageId, section: &Section) -> Result<(), CallError> {
        let mail = self.mail();
        Self::wait(&mail, mail.sync().fetch_part(message, section)).map_err(CallError::from)
    }

    /// Send what an account has queued to go up (an import's messages).
    pub fn drain(&self, account: AccountId) -> Result<mail_runtime::SyncReport, CallError> {
        let mail = self.mail();
        Self::wait(&mail, mail.sync().drain(account)).map_err(CallError::from)
    }

    /// Put an account's rules on its server, never over a script someone else made.
    pub fn push_rules(&self, account: &Configured) -> Result<Pushed, CallError> {
        let mail = self.mail();
        Self::wait(
            &mail,
            mail.rules()
                .push(account, mail_proto::sieve::Takeover::Refuse),
        )
        .map_err(CallError::from)
    }

    /// Set an account's kept vacation reply where its JMAP or Graph server keeps one.
    pub fn put_away(&self, account: &Configured) -> crate::saved::PushDone {
        let mail = self.mail();
        Self::wait(&mail, mail.rules().put_away(account)).into()
    }

    /// How much of an account's storage its server says is used.
    pub fn quota(&self, account: AccountId) -> Result<Option<mail_proto::Storage>, CallError> {
        let mail = self.mail();
        Self::wait(&mail, mail.sync().quota(account)).map_err(CallError::from)
    }

    /// Ask `address`'s domain for its key (Web Key Directory), keeping what it gives.
    pub fn lookup_key(
        &self,
        address: &str,
        now: Timestamp,
    ) -> Result<Option<PgpKey>, crate::protect::PgpError> {
        let mail = self.mail();
        Self::wait(
            &mail,
            mail_core::pgp::lookup_address(self.0.store(), address, now),
        )
        .map_err(crate::protect::PgpError::from)
    }

    /// Search one account's server for `input`.
    pub fn search_server(&self, account: AccountId, input: &str) -> Result<Searched, CallError> {
        let mail = self.mail();
        Self::wait(
            &mail,
            mail_core::server_search::search(&mail, account, input),
        )
        .map_err(CallError::from)
    }

    /// Leave a mailing list the way `found` says.
    pub fn unsubscribe(
        &self,
        found: &mail_logic::unsubscribe::Found,
        http: &reqwest::Client,
        now: Timestamp,
    ) -> Result<mail_logic::unsubscribe::Outcome, CallError> {
        let mail = self.mail();
        Self::wait(
            &mail,
            mail_core::unsubscribe::perform(self.0.store(), found, http, now),
        )
        .map_err(CallError::from)
    }

    /// Find how `address`'s provider is reached.
    pub fn discover(
        &self,
        address: &str,
        now: Timestamp,
    ) -> Result<mail_accounts::discover::Found, mail_accounts::discover::Failed> {
        let mail = self.mail();
        Self::wait(&mail, mail_core::discover::search(address, now))
    }

    /// Follow a JMAP session `url`, without a credential.
    pub fn find_jmap(&self, url: &str) -> Result<String, CallError> {
        let mail = self.mail();
        Self::wait(&mail, mail_core::discover::find_jmap(url)).map_err(CallError::from)
    }

    /// Add an account, or set up again one already here.
    pub fn add_with_password(
        &self,
        address: &str,
        manual: Option<&Setup>,
        microsoft: bool,
        graph: bool,
        now: Timestamp,
        proof: Proof<'_>,
    ) -> Result<Added, CallError> {
        let mail = self.mail();
        let (saved, secrets) = (mail.oauth_clients().saved(), mail.vault());
        Self::wait(
            &mail,
            mail_core::account::add_with_password(
                self.0.store(),
                address,
                manual,
                microsoft,
                graph,
                now,
                proof.of(&saved, &secrets, mail.environment()),
            ),
        )
        .map_err(CallError::from)
    }

    /// Move a Microsoft account onto Graph.
    pub fn switch_to_graph(
        &self,
        account: AccountId,
        now: Timestamp,
        proof: Proof<'_>,
    ) -> Result<Added, CallError> {
        let mail = self.mail();
        let (saved, secrets) = (mail.oauth_clients().saved(), mail.vault());
        Self::wait(
            &mail,
            mail_core::account::switch_to_graph(
                self.0.store(),
                account,
                now,
                proof.of(&saved, &secrets, mail.environment()),
            ),
        )
        .map_err(CallError::from)
    }

    /// Sign in to `address`'s server once, to see that its password is right.
    pub fn check_sign_in(&self, address: &str, now: Timestamp) -> Result<(), CallError> {
        let mail = self.mail();
        let secrets = mail.vault();
        let accounts = mail.roster().map_err(CallError::from)?;
        Self::wait(
            &mail,
            mail_core::sync::check_sign_in(&self.0.store_arc(), &accounts, address, secrets, now),
        )
        .map_err(CallError::from)
    }

    /// Remove an account and what it kept here, and its secrets.
    pub fn remove_account(&self, account: AccountId) -> Result<Removed, RemoveError> {
        let mail = self.mail();
        let secrets = mail.vault();
        Self::wait(
            &mail,
            mail_core::account::remove(self.0.store(), &secrets, account),
        )
    }
}

/// What an add of an account is given to sign it in with: the password it was typed, or the
/// credential a browser sign-in already made. The client adds what only it has, the keyring and the
/// OAuth clients.
pub struct Proof<'a> {
    /// The password for a password account. `None`, or an empty one, is no password.
    pub password: Option<&'a mail_logic::password::Password>,
    /// Handed the address to open when the account signs in in a browser, before the sign-in
    /// waits for it. Called on the thread the add runs on.
    pub on_url: &'a dyn Fn(&str),
    /// The credential a sign-in already obtained, for an account that signs in in a browser.
    /// `None` signs in here.
    pub signed: Option<&'a account_core::Credential>,
}

impl<'a> Proof<'a> {
    fn of(
        self,
        saved: &'a mail_core::ClientRegistry,
        secrets: &'a mail_secrets::Vault,
        environment: &'a Environment,
    ) -> Credentials<'a> {
        Credentials {
            password: self.password,
            saved,
            secrets,
            environment,
            on_url: self.on_url,
            signed: self.signed,
        }
    }
}

impl std::fmt::Debug for Proof<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proof").finish_non_exhaustive()
    }
}

/// What a sign-in in the browser is given: [`mail_core::account::Direct`] but the store, which is
/// the client's.
#[derive(Clone, Copy)]
pub struct SignIn<'a> {
    pub browse: &'a dyn Fn(&str) -> std::io::Result<()>,
    pub profiles: &'a mail_core::account::direct::Profiles,
    pub wait: std::time::Duration,
    pub now: Timestamp,
}

impl std::fmt::Debug for SignIn<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn").finish_non_exhaustive()
    }
}

impl Net<'_> {
    /// Add an account by signing in to `issuer` in the browser, until `cancel` ends it.
    pub fn sign_in(
        &self,
        issuer: account_provider::Issuer,
        mode: mail_logic::account::Mode,
        given: SignIn<'_>,
        cancel: impl Future<Output = ()>,
    ) -> Result<Added, mail_accounts::sign_in::SignInError> {
        let mail = self.mail();
        let (saved, secrets) = (mail.oauth_clients().saved(), mail.vault());
        let SignIn {
            browse,
            profiles,
            wait,
            now,
        } = given;
        Self::wait(
            &mail,
            mail_core::account::sign_in_with(
                issuer,
                mode,
                mail_core::account::Direct {
                    store: self.0.store(),
                    secrets: &secrets,
                    saved: &saved,
                    environment: mail.environment(),
                    browse,
                    profiles,
                    wait,
                    now,
                },
                cancel,
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_never_told_how_to_reach_servers_says_so_once_and_still_answers() {
        let store = Arc::new(mail_store::testing::in_memory());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let client = Client::inline(
            store,
            mail_core::mail::Clock::system(),
            runtime.handle().clone(),
        );
        let _ = client.net().vault();
        let _ = client.net().vault();
        assert!(UNREACHED_SAID.is_completed());
    }

    /// The fetcher's accounts and a pass's accounts are read with the same choices: the config
    /// directory is the one the program's `Mail` was made with, and none until it says.
    #[test]
    fn the_config_directory_is_the_one_the_program_made_its_mail_with() {
        let store = Arc::new(mail_store::testing::in_memory());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let handle = runtime.handle().clone();
        let client = Client::inline(store, mail_core::mail::Clock::system(), handle.clone());
        assert_eq!(client.config_dir(), None, "not reached yet");

        let dir = std::path::PathBuf::from("/nowhere/mailo-config");
        let given = dir.clone();
        client.reach(Reach::new(move |store| {
            Mail::new(store, handle.clone()).with_config(Some(given.clone()))
        }));
        assert_eq!(client.config_dir(), Some(dir));
    }
}
