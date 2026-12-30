//! Adding an account, and running one sync pass.
//!
//! This is where the pieces meet a real server, so it is also where the honest boundaries are:
//! a password is read from the environment rather than invented, and an OAuth account says what
//! it still needs rather than pretending to be configured.
//!
//! What was done comes back as values ([`Added`], [`Listed`]); the words for it are the front-end's.

use crate::environment::Environment;
use crate::error::{CoreError, Logged};
use crate::sync::SyncError;
use mail_auth::Credential;
use mail_auth::OAuthClient;
use mail_auth::SecretText;
use mail_auth::{ClientRegistry, CredentialError, ExchangeFault, SecretTrouble, clients, tokens};
use mail_domain::AccountId;
use mail_domain::OAuthIssuer;
use mail_domain::id::new_account_id;
use mail_domain::providers::Provider;
use mail_domain::*;
use mail_store::account::NewAccount;
use mail_store::{Reads, Store};

mod advice;
pub mod direct;
mod error;
mod remove;
mod switch;

/// What the person sets of an account in the store: what it is called, whether it syncs, and
/// whether its labels are kept on its server.
pub use mail_store::account::{Syncing, set_description, set_keep_labels, set_syncing};

pub use advice::{no_client_id, no_credential};
pub use direct::{Direct, sign_in_with};
pub use error::AccountError;
use mail_logic::account::{ClientRecord, MicrosoftRoute, Outcome, RemoveError, Setup};
pub use remove::{Removed, remove};
pub use switch::{graph_offer, switch_to_graph};

/// How a Microsoft 365 account receives: `--receive imap`, `--receive graph`, or neither named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receive {
    /// Over IMAP, named so.
    Imap,
    /// Through Microsoft Graph, named so. Sends through Graph too.
    Graph,
    /// Neither named: through Graph for a Microsoft account that is new here, as
    /// Thunderbird and Evolution set Microsoft 365 up, and as it already does for one that is
    /// here ([`add_receiving`] never moves an account off IMAP unasked).
    Usual,
}

/// What adding an account did, for a front-end to word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// The address as stored: lowercased.
    pub address: String,
    pub account: AccountId,
    /// The address was already here, and kept its account id.
    pub updated: bool,
    pub outcome: Outcome,
}

/// One account of the list, with what it still needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub address: String,
    /// What the person calls it, when they gave it a name.
    pub description: Option<String>,
    pub syncing: Syncing,
    pub state: Readiness,
    /// The folders it fetches, where the store could say.
    pub syncs: Option<Vec<String>>,
}

/// Whether an account can sync, and what it waits for if not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// Kept on this computer: nothing to sync, no credential to have.
    Local,
    Ready,
    /// An OAuth account that has not signed in.
    NotSignedIn,
    /// A password account with no password stored.
    NoCredential,
    /// The keyring did not answer (locked, or not reachable), so whether there is a credential
    /// is not known. `why` says which, in plain words.
    KeyringUnreachable {
        why: &'static str,
    },
}

impl crate::mail::AccountOps<'_> {
    /// Configure an account from its address, with the password or token the environment gave.
    /// See [`add`].
    pub async fn add(
        &self,
        account: Requested<'_>,
        on_url: &(dyn Fn(&str) + Sync),
    ) -> Result<Added, CoreError> {
        let mail = self.0;
        let before = self.before(account.address).await?;
        let added = add(
            mail.store(),
            account,
            mail.environment(),
            &mail.vault(),
            &mail.saved_clients(),
            on_url,
            mail.now(),
        )
        .await?;
        self.tried(added, before, mail.now()).await
    }

    /// What is kept of the account at `address`, if it is here, before it is added again.
    pub(crate) async fn before(&self, address: &str) -> Result<Before, CoreError> {
        let mail = self.0;
        let stored = {
            let mut read = mail.store().read().await?;
            mail_store::account::by_address(&mut read, &address.to_lowercase()).await?
        };
        let Some(stored) = stored else {
            return Ok(Before(None));
        };
        let secrets = mail.vault();
        Ok(Before(Some(Box::new(Held {
            incoming: secret(&secrets, &stored.id, mail_auth::Slot::IncomingPassword).await?,
            outgoing: secret(&secrets, &stored.id, mail_auth::Slot::OutgoingPassword).await?,
            id: stored.id,
            plan: stored.plan,
            caps: stored.caps,
        }))))
    }

    /// `added` once its server has taken the password or token it was given, tried now, while the
    /// person is still there to correct it: an add only files it.
    ///
    /// An account that is new and cannot be tried is not kept, so nobody is left with one that
    /// says "sign in again" and can only be removed. One that was already here stays as it was
    /// `before`, its servers, user name and password, where the incoming server refused what it
    /// was given; where the server could not be asked, the new ones stay, as they may well be
    /// right. One whose password the incoming server takes is kept, whatever the server for
    /// sending says ([`Outcome::SendingRefused`]), and sends what waited for it.
    pub(crate) async fn tried(
        &self,
        mut added: Added,
        before: Before,
        now: jiff::Timestamp,
    ) -> Result<Added, CoreError> {
        if !matches!(added.outcome, Outcome::PasswordStored { .. }) {
            return Ok(added);
        }
        let mail = self.0;
        let accounts = mail.roster().await?;
        let tried =
            crate::sync::check_sign_in(mail.store(), &accounts, &added.address, mail.vault(), now);
        match tried.await {
            Ok(()) => {}
            Err(CoreError::Sync(SyncError::SendingRefused { host, said, .. })) => {
                let why = mail_logic::fetch::said(&said, mail_logic::fetch::REASON_AT_MOST)
                    // A refusal whose words are all unprintable is still a refusal.
                    .unwrap_or(said);
                added.outcome = Outcome::SendingRefused { host, why };
            }
            Err(failed) => {
                let refused = matches!(failed, CoreError::Sync(SyncError::SignInRefused { .. }));
                match before.0 {
                    Some(held) if refused => {
                        self.put_back(*held, now)
                            .await
                            .or_log("the account that could not sign in could not be put back");
                    }
                    Some(_) => {}
                    None => {
                        self.remove(added.account)
                            .await
                            .or_log("the account that could not sign in is still here");
                    }
                }
                return Err(failed);
            }
        }
        // `updated`: a new account has nothing waiting.
        if added.updated {
            send_what_waited(mail.store(), &added.account, now).await?;
        }
        Ok(added)
    }

    /// The account as `held` has it.
    async fn put_back(&self, held: Held, now: jiff::Timestamp) -> Result<(), CoreError> {
        let mail = self.0;
        let mut write = mail.store().write().await?;
        mail_store::account::put(
            &mut write,
            &NewAccount {
                id: &held.id,
                plan: &held.plan,
                caps: held.caps.as_ref(),
                at: now,
            },
        )
        .await?;
        write.commit().await?;
        let secrets = mail.vault();
        for (slot, kept) in [
            (mail_auth::Slot::IncomingPassword, held.incoming),
            (mail_auth::Slot::OutgoingPassword, held.outgoing),
        ] {
            let entry = mail_auth::Entry::new(&held.id, slot);
            match kept {
                Some(credential) => secrets.set(&entry, &credential).await?,
                None => secrets.delete(&entry).await?,
            }
        }
        Ok(())
    }

    /// Every account, with what each one still needs. See [`list`].
    pub async fn list(&self) -> Result<Vec<Listed>, CoreError> {
        list(self.0.store(), &self.0.roster().await?, &self.0.vault()).await
    }

    /// Remove `account` and everything kept of it here. See [`remove`].
    ///
    /// What the person chose for how it is synced (`offline.json`) goes with it, when the handle
    /// knows where that is kept ([`crate::Mail::with_config`]): a setting left behind is never
    /// asked about, but it is not worth keeping either.
    pub async fn remove(&self, account: AccountId) -> Result<Removed, RemoveError> {
        let removed = remove(self.0.store(), &self.0.vault(), account.clone()).await?;
        if let Some(config) = self.0.config_dir() {
            crate::offline::change(config, |kept| kept.without(account))
                .or_log("the removed account's syncing choices could not be dropped");
        }
        Ok(removed)
    }

    /// The local-only account, created the first time something is kept in it.
    pub async fn local(&self) -> Result<AccountId, CoreError> {
        local(self.0.store(), self.0.now()).await
    }
}

/// An account as it was before it was added again; `None` for one that was not here.
pub(crate) struct Before(Option<Box<Held>>);

/// What an add can change of an account that is here.
struct Held {
    id: AccountId,
    plan: AccountPlan,
    caps: Option<AccountCaps>,
    incoming: Option<Credential>,
    outgoing: Option<Credential>,
}

/// What is kept in `slot` of `account`, `None` when nothing that can be read is. A keyring that
/// does not answer is the error: what it holds could not be put back.
async fn secret(
    secrets: &mail_auth::Vault,
    account: &AccountId,
    slot: mail_auth::Slot,
) -> Result<Option<Credential>, CoreError> {
    match secrets.get(&mail_auth::Entry::new(account, slot)).await {
        Ok(credential) => Ok(Some(credential)),
        Err(error) => match SecretTrouble::of_vault(&error) {
            SecretTrouble::Absent => Ok(None),
            SecretTrouble::Unreachable(_) => Err(error.into()),
        },
    }
}

/// File the credential a finished browser sign-in made for `account`, whoever asked for the
/// sign-in: the one thing each way of signing in ends in.
pub(crate) async fn file_sign_in(
    store: &Store,
    secrets: &mail_auth::Vault,
    account: &AccountId,
    plan: &AccountPlan,
    credential: &Credential,
    now: jiff::Timestamp,
) -> Result<(), CoreError> {
    {
        // A renewal under way finishes first, so it cannot write over this.
        let _turn = secrets.lock_account(account).await;
        // Incoming and outgoing share this one OAuth credential: the scopes cover IMAP and SMTP
        // together, and storing it twice would mean refreshing it twice.
        secrets
            .set(
                &mail_auth::Entry::new(account, mail_auth::Slot::IncomingPassword),
                credential,
            )
            .await?;
        // A Graph token kept from an earlier sign-in is let go of: it is renewed by itself, with
        // a refresh token this client may not be the one to spend, and would be refused however
        // often the person signed in.
        if plan.outgoing == Outgoing::Graph {
            secrets
                .delete(&mail_auth::Entry::new(
                    account,
                    mail_auth::Slot::OutgoingPassword,
                ))
                .await?;
        }
    }
    send_what_waited(store, account, now).await
}

/// Make what was parked for `account`'s sign-in due at `now`.
async fn send_what_waited(
    store: &Store,
    account: &AccountId,
    now: jiff::Timestamp,
) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    mail_store::outbox::unpark(&mut write, account, now).await?;
    write.commit().await?;
    Ok(())
}

/// Which account to add, as the command line or the window named it: the address, and the answers
/// that decide which preset it is set up from.
#[derive(Debug, Clone, Copy)]
pub struct Requested<'a> {
    pub address: &'a str,
    /// Servers named by hand, for an address the preset table does not cover.
    pub manual: Option<&'a Setup>,
    /// `--microsoft`: a Microsoft account, whatever its domain.
    pub microsoft: bool,
    /// `--send graph`: sent through Microsoft Graph.
    pub graph: bool,
    pub receive: Receive,
}

/// Configure an account from its address.
///
/// The preset supplies hosts, ports and expected capabilities; the credential comes from the
/// environment (`env`) and goes straight to `secrets`, the keyring. Nothing about a password is
/// persisted in SQLite, which is the whole reason `Credential` exists as a separate type.
pub async fn add(
    store: &Store,
    account: Requested<'_>,
    env: &Environment,
    secrets: &mail_auth::Vault,
    saved: &ClientRegistry,
    on_url: &(dyn Fn(&str) + Sync),
    now: jiff::Timestamp,
) -> Result<Added, CoreError> {
    // A JMAP account given `MAILO_JMAP_TOKEN` signs in with that token as a bearer; the token
    // then travels where a password would, through `Credentials`, so the window can do the same
    // by naming `HttpAuth::Bearer` itself.
    let token = env.jmap_token.clone();
    let bearer;
    let (manual, secret) = match (account.manual, token) {
        (Some(mail_logic::account::Setup::Jmap { session, login, .. }), Some(token)) => {
            bearer = mail_logic::account::Setup::Jmap {
                session: session.clone(),
                login: login.clone(),
                auth: HttpAuth::Bearer,
            };
            (Some(&bearer), Some(token))
        }
        (manual, _) => (manual, env.password.clone()),
    };
    let password = secret.map(mail_logic::password::Password::new);
    add_receiving(
        store,
        Requested { manual, ..account },
        now,
        Credentials {
            password: password.as_ref(),
            saved,
            secrets,
            environment: env,
            on_url,
            signed: None,
        },
    )
    .await
}

/// Where [`add_with_password`] gets a credential, and where it keeps one.
pub struct Credentials<'a> {
    /// The password for a password account. `None`, or an empty one, is no password.
    pub password: Option<&'a mail_logic::password::Password>,
    /// The OAuth clients earlier sign-ins recorded.
    pub saved: &'a ClientRegistry,
    /// Where the password or the sign-in's token is put.
    pub secrets: &'a mail_auth::Vault,
    /// What the program was started with: the OAuth client typed there is the one that signs in.
    pub environment: &'a Environment,
    /// Handed the address to open when the account signs in in a browser, before the sign-in
    /// waits for it. The command line prints it; the window shows it and opens a browser.
    /// Called from inside the add, on whichever thread is running it.
    pub on_url: &'a (dyn Fn(&str) + Sync),
    /// The OAuth credential a sign-in already obtained, for an account that signs in in a browser:
    /// the add window signs in first and asks for the confirmation after, so the browser is not
    /// opened a second time here. `None` signs in here, as the command line does.
    pub signed: Option<&'a Credential>,
}

// By hand: the password's own `Debug` already redacts it, and the credential store has none.
impl std::fmt::Debug for Credentials<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("password", &self.password)
            .finish_non_exhaustive()
    }
}

/// [`add`], with the password handed over rather than read from the environment, and the
/// credential store named.
///
/// The window's Add account step calls this: setting `MAILO_PASSWORD` from a running window
/// would mean writing the environment while other threads read it. `add` calls it with the
/// environment's value and the platform keyring.
/// The password goes to `secrets` and nowhere else — not SQLite, not a file, not the value this
/// returns. (Minting a Graph token for `--send graph` goes through the same `secrets`.)
pub async fn add_with_password(
    store: &Store,
    address: &str,
    manual: Option<&mail_logic::account::Setup>,
    microsoft: bool,
    graph: bool,
    now: jiff::Timestamp,
    credentials: Credentials<'_>,
) -> Result<Added, CoreError> {
    add_receiving(
        store,
        Requested {
            address,
            manual,
            microsoft,
            graph,
            receive: crate::account::Receive::Imap,
        },
        now,
        credentials,
    )
    .await
}

/// [`add_with_password`], with how mail is read named: `--receive graph` for a Microsoft tenant
/// that has switched IMAP off.
pub async fn add_receiving(
    store: &Store,
    account: Requested<'_>,
    now: jiff::Timestamp,
    credentials: Credentials<'_>,
) -> Result<Added, CoreError> {
    let Credentials {
        password,
        saved,
        secrets,
        environment,
        on_url,
        signed,
    } = credentials;
    let Requested {
        address,
        manual,
        microsoft,
        graph,
        receive,
    } = account;
    // Normalised once, here, and used for the preset, the stored plan and the stored column
    // alike. `known` deliberately keeps the address exactly as typed, and the accounts
    // table deliberately lowercases it — so without this the plan and the column disagree in
    // case, and anything deriving a login name from one gets a different answer than anything
    // deriving it from the other. A mail server that is case-sensitive about the local part
    // then rejects one of them with nothing to explain why.
    let address = address.to_lowercase();
    let preset = match manual {
        // Named explicitly, so no guessing from a domain that says nothing.
        _ if microsoft && receive == crate::account::Receive::Graph => {
            mail_domain::presets::receive_through_graph(mail_domain::presets::microsoft_preset(
                &address, now,
            ))
        }
        // `--microsoft` names a Microsoft account, which reads through Graph unless its
        // sending was named too: that is a choice only an IMAP account has.
        _ if microsoft && receive == crate::account::Receive::Usual && !graph => {
            mail_domain::presets::microsoft_for(&address, now)
        }
        _ if microsoft && graph => mail_domain::presets::send_through_graph(
            mail_domain::presets::microsoft_preset(&address, now),
        ),
        _ if microsoft => mail_domain::presets::microsoft_preset(&address, now),
        // Explicit servers win over the table. Someone who names a host means that host, even
        // for a domain a preset happens to cover.
        Some(mail_logic::account::Setup::Imap(manual)) => {
            mail_domain::presets::manual(&address, manual, now)
        }
        Some(mail_logic::account::Setup::Pop3(manual)) => {
            mail_domain::presets::manual_pop3(&address, manual)
        }
        // The secret in `credentials.password` is a password sent as HTTP Basic, or a bearer
        // token, as the setup says.
        Some(mail_logic::account::Setup::Jmap {
            session: Some(session),
            login,
            auth,
        }) => {
            let session = url::Url::parse(session).map_err(|_| {
                CoreError::from(AccountError::NoJmapSession {
                    address: address.clone(),
                })
            })?;
            let mut preset = mail_domain::presets::jmap(&address, session, *auth);
            if let (Some(name), AuthPlan::Password { username, .. }) =
                (login, &mut preset.plan.auth)
            {
                *username = Username::Literal(name.clone());
            }
            preset
        }
        // Discovery fills the URL in before this runs (`discover::before_add_jmap`); a caller
        // that skipped it gets told how to name the server instead.
        Some(mail_logic::account::Setup::Jmap { session: None, .. }) => {
            return Err(CoreError::from(AccountError::NoJmapSession { address }));
        }
        // Found by discovery and already shown to the user, who said yes. The address is set
        // again because it is the one normalised here that the stored column will hold.
        Some(mail_logic::account::Setup::Discovered(found)) => {
            let mut preset = (**found).clone();
            preset.plan.address = address.clone();
            preset
        }
        None => match mail_discover::known(&address, now) {
            Some(preset) => preset,
            None => {
                let known = mail_domain::providers::google().domains.join(", ");
                return Err(CoreError::from(AccountError::NoPreset { address, known }));
            }
        },
    };

    // Signed in before anything is written, so one that is declined, or is someone else's, leaves
    // no account behind and one that is here as it was.
    let signed = match signed {
        Some(credential) => Some(credential.clone()),
        None => {
            let ask = Asking {
                saved,
                environment,
                on_url,
            };
            sign_in_first(store, &address, &preset, receive, ask, now).await?
        }
    };

    // An address that is already here keeps its account id, and re-running is not an error.
    //
    // Every message this program prints about a missing credential says to re-run this command:
    // that is how a client id is supplied, and how a password is. It used to fail the second
    // time with `UNIQUE constraint failed: accounts.address` — a raw SQLite error, and a dead
    // end, because no other command finishes a half-configured account either. The id in
    // particular must be the *existing* one: it is the keyring key, so minting a fresh one
    // would orphan a credential already stored and a working account would quietly stop working.
    // So a store that cannot say is a failure, not an account that is not here.
    // The lookups and the write are one transaction, so what is reused is what is replaced; it is
    // committed before the credential is asked of the keyring.
    let mut write = store.write().await?;
    let stored = mail_store::account::by_address(&mut write, &address).await?;
    let existing: Option<AccountId> = stored.as_ref().map(|stored| stored.id.clone());
    let account = existing
        .clone()
        .unwrap_or_else(mail_domain::id::new_account_id);
    // Signing an IMAP account in again is not a reason to move it to Graph.
    let preset = match stored.map(|stored| stored.plan) {
        Some(plan) => kept_on_imap(plan, preset, receive),
        None => preset,
    };

    // The preset leaves `identities` empty on purpose: minting one needs an `IdentityId` and
    // an `AccountId`, which would make a preset impure and invent an account id no row
    // matches. Creating the account is where both exist, so this is where the default identity
    // is built — and without it nothing can be sent, because a draft names the identity it is
    // from and `mail_domain::mime::build` reads the `From` header out of it.
    let mut plan = preset.plan;
    // Reuse the identity too, where there is one. `mailo signature` writes to that row, and
    // replacing it on a re-run would silently delete a signature the user had set — the sort of
    // loss nobody notices until it has gone out on a week of mail.
    // A store that cannot read it fails the add rather than overwrite what it could not read.
    let established: Option<Identity> = match &existing {
        Some(account) => default_identity(&mut write, account).await?,
        None => None,
    };
    let from_email: EmailAddress = address.parse()?;
    let identity = established.unwrap_or_else(|| Identity {
        id: IdentityId::generate(),
        account: account.clone(),
        from: Address {
            // No display name. Inventing one from the local part produces "S1234567", and a
            // name the user did not choose is worse than no name: it goes out on every message.
            name: None,
            email: from_email,
        },
        reply_to: None,
        signature: None,
        default: IsDefault::Default,
    });
    plan.identities = vec![identity.clone()];

    mail_store::account::put(
        &mut write,
        &NewAccount {
            id: &account,
            plan: &plan,
            caps: Some(&unobserved(&preset.expected_caps)),
            at: now,
        },
    )
    .await?;
    // Signed in again: contacts that waited on it are tried at the next pass.
    mail_store::contact::forgive_sources(&mut write, &account).await?;
    // And the rules and reply its server refused.
    mail_store::owed::forgive(&mut write, &account).await?;
    write.commit().await?;

    let updated = existing.is_some();
    // A JMAP bearer token is kept where a password would be.
    let bearer = matches!(
        plan.incoming,
        Incoming::Jmap {
            auth: HttpAuth::Bearer,
            ..
        }
    );
    let outcome = match &plan.auth {
        AuthPlan::Password { username, sasl } => {
            let login = username.resolve(&address);
            match password {
                Some(password) if !password.is_empty() => {
                    for purpose in [
                        mail_auth::Slot::IncomingPassword,
                        mail_auth::Slot::OutgoingPassword,
                    ] {
                        let key = mail_auth::Entry::new(&account, purpose);
                        let value =
                            Credential::Password(SecretText::new(password.expose().to_owned()));
                        secrets.set(&key, &value).await?;
                    }
                    Outcome::PasswordStored {
                        bearer,
                        login,
                        // Said here rather than at the first sync, where it arrives as an
                        // authentication failure with nothing to say it was never going to work.
                        warning: incoming_host(&plan)
                            .and_then(mail_domain::presets::password_warning),
                    }
                }
                // Saying what is missing beats a half-configured account that fails later
                // with a less obvious message.
                _ => Outcome::PasswordMissing {
                    jmap: matches!(plan.incoming, Incoming::Jmap { .. }),
                    login,
                    sasl: sasl.clone(),
                },
            }
        }
        AuthPlan::OAuth { issuer, scopes } => {
            match client_for(issuer, environment, saved).zip(signed) {
                Some(((client, typed), credential)) => {
                    file_sign_in(store, secrets, &account, &plan, &credential, now).await?;
                    // Minted now rather than at the first send, so a permission the tenant withheld
                    // is reported while the user is still at the setup command — not hours later as
                    // a draft that will not leave.
                    let graph = if plan.outgoing == Outgoing::Graph {
                        let reach = GraphReach::of(&plan);
                        let refused =
                            graph_refused(account.clone(), &client, reach, secrets, now).await;
                        Some((reach, refused))
                    } else {
                        None
                    };
                    // A client the registry already has is not recorded again. One typed in the
                    // environment is remembered, because renewing an access token an hour from now
                    // needs the same client id and nothing else will have it. Without this the
                    // account signs in, works, expires, and cannot be renewed — the environment
                    // variable that configured it is long gone by then.
                    let client = match remember(typed.then_some(&client)) {
                        Ok(Some(path)) => ClientRecord::Recorded(path),
                        Ok(None) => ClientRecord::NotRecorded,
                        // Not fatal: the account works until the token expires, and saying so is
                        // better than discarding a sign-in the user just completed in a browser.
                        Err(why) => ClientRecord::Failed(why.to_string()),
                    };
                    match graph {
                        Some((reach, Some(why))) => Outcome::MailRefused { reach, why, client },
                        graph => Outcome::SignedIn {
                            graph: graph.map(|(reach, _)| reach),
                            client,
                        },
                    }
                }
                // Carrying the flags into the suggested command, because the address alone does
                // not reproduce this account: `--microsoft` is precisely the information the
                // preset table does not have, and a re-run without it fails to find any preset
                // at all. Advice that does not work when followed is worse than none.
                //
                // No client at hand: the registry handed in has none for this issuer, and the
                // environment names none.
                // The honest thing is to say exactly what is missing — not to look configured and
                // fail at first connect.
                _ => Outcome::NeedsClientId {
                    issuer: issuer.clone(),
                    scopes: scopes.clone(),
                    route: match (microsoft, graph, receive) {
                        (true, _, crate::account::Receive::Graph) => {
                            MicrosoftRoute::ReceiveThroughGraph
                        }
                        // `--receive imap --send smtp`, where plain `--microsoft` would read
                        // through Graph.
                        (true, false, crate::account::Receive::Imap) => MicrosoftRoute::Imap,
                        (true, true, _) => MicrosoftRoute::SendThroughGraph,
                        (true, false, _) => MicrosoftRoute::Microsoft,
                        _ => MicrosoftRoute::Other,
                    },
                },
            }
        }
    };
    crate::provider::icon::fetch_if_missing(
        mail_discover::provider::provider(&plan),
        environment.program,
    )
    .await;
    Ok(Added {
        address,
        account,
        updated,
        outcome,
    })
}

/// The local-only account, created the first time something is kept in it.
///
/// No identity and no credential: it sends nothing and signs in nowhere. Its capabilities are
/// stored like any account's, because everything that lists accounts reads them.
pub async fn local(store: &Store, now: jiff::Timestamp) -> Result<AccountId, CoreError> {
    let address = mail_domain::presets::LOCAL_FOLDERS;
    let mut write = store.write().await?;
    if let Some(account) = mail_store::account::by_address(&mut write, address).await? {
        return Ok(account.id);
    }
    let account = new_account_id();
    let preset = mail_domain::presets::local_folders(now);
    mail_store::account::put(
        &mut write,
        &NewAccount {
            id: &account,
            plan: &preset.plan,
            caps: Some(&preset.expected_caps),
            at: now,
        },
    )
    .await?;
    write.commit().await?;
    Ok(account)
}

/// What [`sign_in_first`] opens the browser with, out of [`Credentials`].
pub(crate) struct Asking<'a> {
    pub saved: &'a ClientRegistry,
    pub environment: &'a Environment,
    pub on_url: &'a (dyn Fn(&str) + Sync),
}

/// The browser sign-in the account at `address` needs to be set up as `preset`. `None` for one
/// that signs in another way, or when there is no client to sign in with. Writes nothing.
pub(crate) async fn sign_in_first(
    store: &Store,
    address: &str,
    preset: &mail_domain::presets::Preset,
    receive: Receive,
    ask: Asking<'_>,
    now: jiff::Timestamp,
) -> Result<Option<Credential>, CoreError> {
    let stored = {
        let mut read = store.read().await?;
        mail_store::account::by_address(&mut read, address).await?
    };
    let plan = match stored {
        Some(stored) => kept_on_imap(stored.plan, preset.clone(), receive).plan,
        None => preset.plan.clone(),
    };
    let AuthPlan::OAuth { issuer, scopes } = &plan.auth else {
        return Ok(None);
    };
    let Some((client, _)) = client_for(issuer, ask.environment, ask.saved) else {
        return Ok(None);
    };
    authorize(&client, scopes, address, ask.on_url, now)
        .await
        .map(Some)
}

/// `found`, unless the account is already here reading a Microsoft mailbox over IMAP and Graph
/// was not asked for by name: then its own plan, with what `found` expects of the server.
///
/// Discovery now offers a Microsoft address Graph, so adding such an account again — to
/// sign in again, the way every refusal says to — would otherwise move it off IMAP without a
/// word. Thunderbird does not migrate an account either: a new type is the person's choice,
/// made with [`switch_to_graph`] or `--receive graph`.
fn kept_on_imap(
    stored: AccountPlan,
    found: mail_domain::presets::Preset,
    receive: crate::account::Receive,
) -> mail_domain::presets::Preset {
    let microsoft_imap = stored.incoming.caps().writes_mailboxes
        && matches!(
            stored.auth,
            AuthPlan::OAuth {
                issuer: OAuthIssuer::Microsoft,
                ..
            }
        );
    if microsoft_imap
        && found.plan.incoming == Incoming::Graph
        && receive != crate::account::Receive::Graph
    {
        let expected_caps = mail_domain::presets::microsoft_preset(
            &stored.address,
            found.expected_caps.observed_at,
        )
        .expected_caps;
        return mail_domain::presets::Preset {
            plan: with_current_scopes(stored, mail_domain::providers::microsoft()),
            expected_caps,
        };
    }
    found
}

/// `plan`, asking for what `provider`'s row says an account of its shape signs in with now, not
/// what it said when the account was added: a permission added since is granted by signing in
/// again, and one taken out is no longer asked for.
pub(crate) fn with_current_scopes(mut plan: AccountPlan, provider: &Provider) -> AccountPlan {
    if let AuthPlan::OAuth { scopes, .. } = &mut plan.auth {
        *scopes = mail_domain::presets::scopes_for(provider, &plan.incoming, &plan.outgoing);
    }
    plan
}

/// A preset's capabilities as an account is stored with them: an expectation, never an
/// observation.
///
/// Stamped as observed at the epoch, so the first pass asks the server (`caps_are_stale`)
/// instead of believing the preset for a day. Stamped as observed now, a Microsoft 365 account
/// added this morning kept the preset's empty folder roles and `MOVE` absent until tomorrow, and
/// one signed in again had the roles its server had already given wiped back to the guess. The
/// local account is the exception: its capabilities are the truth, with no server to ask.
pub(crate) fn unobserved(expected: &AccountCaps) -> AccountCaps {
    AccountCaps {
        observed_at: jiff::Timestamp::UNIX_EPOCH,
        ..expected.clone()
    }
}

/// The OAuth client to sign in with: from the environment, or else the one recorded by an
/// earlier sign-in.
///
/// The recorded one is what makes re-running this command work as its own advice says — to
/// change how an account sends, say — without digging the client id back out of a portal.
///
/// The client, and whether it came from the environment (and so is to be remembered).
fn client_for(
    issuer: &OAuthIssuer,
    env: &Environment,
    saved: &ClientRegistry,
) -> Option<(OAuthClient, bool)> {
    // One typed names no server, so it is only ever for an issuer mailo knows the server of.
    if let Some(client_id) = env.oauth_client_id.as_deref()
        && let Some(typed) = clients::entry(issuer, client_id, env.oauth_client_secret.as_deref())
    {
        // Google issues one with every "Desktop app" client and refuses the exchange without
        // it; Microsoft's public clients want none. Read here rather than demanded, so the
        // issuer that does not need one is not asked for it.
        return Some((typed, true));
    }
    clients::client(saved, issuer).map(|client| (client.clone(), false))
}

/// The OAuth client an address's sign-in would use for `issuer`: the one typed in the environment,
/// else one the registry holds. `None` is a sign-in that cannot start, and the one thing to say is
/// where to get a client id ([`no_client_id`]).
pub fn oauth_client(
    issuer: &OAuthIssuer,
    env: &Environment,
    saved: &ClientRegistry,
) -> Option<OAuthClient> {
    client_for(issuer, env, saved).map(|(client, _)| client)
}

/// Mint the Graph token of an account that uses Graph for `reach`, and why Microsoft refused it,
/// if it did. Only Microsoft's own no is a refusal: one that could not be asked is minted by the
/// next pass, which says what stops it.
async fn graph_refused(
    account: AccountId,
    client: &OAuthClient,
    reach: GraphReach,
    secrets: &mail_auth::Vault,
    now: jiff::Timestamp,
) -> Option<String> {
    match tokens::graph_token(account, client, reach, secrets, now).await {
        Ok(_) => None,
        // Which answers are a no is the exchange's to tell (`mail_auth::oauth`).
        Err(
            why @ CredentialError::Exchange {
                fault: ExchangeFault::Refused,
                ..
            },
        ) => {
            let words = why.to_string();
            // An error always has words; were they all unprintable, they are still a refusal.
            Some(
                mail_logic::fetch::said(&words, mail_logic::fetch::REASON_AT_MOST).unwrap_or(words),
            )
        }
        Err(why) => {
            log::warn!("the Graph token could not be minted yet: {why}");
            None
        }
    }
}

/// Record a client typed in the environment in mailo's `oauth.json` ([`mail_auth::clients`]),
/// so the account can be renewed later. `None` in, nothing recorded. Returns where it was written,
/// or `None` when this machine has no config directory to write to, which is not a failure, just
/// an installation that will need the variable again.
fn remember(typed: Option<&OAuthClient>) -> Result<Option<std::path::PathBuf>, CoreError> {
    let Some(client) = typed else {
        return Ok(None);
    };
    clients::remember(clients::recorded_path().as_deref(), client).map_err(CoreError::from)
}

/// Run the browser sign-in for the account at `address` and return the resulting credential.
///
/// A browser may be signed in as someone else, and answers for them without asking. So the issuer
/// is asked whose account it was, and another's is refused: kept, it would read and send as them
/// under this address.
///
/// Waits for the person, and deliberately so: this is a one-shot setup command, the user is
/// watching, and there is nothing else for the process to do while they sign in. The window's
/// add-account step waits on it too, as a task of the client's.
pub async fn authorize(
    client: &OAuthClient,
    scopes: &[String],
    address: &str,
    on_url: &(dyn Fn(&str) + Sync),
    now: jiff::Timestamp,
) -> Result<Credential, CoreError> {
    let scopes = direct::with_identity(scopes.to_vec(), &client.issuer);
    let credential =
        mail_auth::authorize::sign_in(client, &scopes, Some(address), on_url, now).await?;
    let whom = mail_auth::authorize::whoami(client, &credential, now).await?;
    if !whom.is(address) {
        return Err(CoreError::from(AccountError::SignedInAsAnother {
            asked: address.to_owned(),
            signed: whom.address,
        }));
    }
    Ok(credential)
}

/// Accounts, with what each one still needs.
pub async fn list(
    store: &Store,
    accounts: &mail_logic::accounts::Accounts,
    secrets: &mail_auth::Vault,
) -> Result<Vec<Listed>, CoreError> {
    let mut read = store.read().await?;
    let stored_accounts = mail_store::account::list(&mut read).await?;

    // Which folders each account fetches, so a listing can answer "why is my Sent folder
    // empty" without the user having to guess. A store that cannot answer is not an error here:
    // this command's job is to list accounts.
    let folders = crate::sync::mailboxes_by_account(&mut read, accounts)
        .await
        .or_log_default("account list: the folders each account fetches could not be read");
    // The snapshot is let go before the keyring is asked, which may take as long as a person.
    drop(read);
    let local = accounts.local();

    let mut out = Vec::new();
    for stored in stored_accounts {
        let (account, address) = (stored.id, stored.plan.address);
        let (description, syncing) = (stored.description, stored.syncing);
        // Asked of the keyring for no reason otherwise: there is no credential to have.
        if local.contains(&account) {
            out.push(Listed {
                address,
                description,
                syncing,
                state: Readiness::Local,
                syncs: None,
            });
            continue;
        }
        let read = secrets
            .get(&mail_auth::Entry::new(
                &account,
                mail_auth::Slot::IncomingPassword,
            ))
            .await
            .map(|_| ())
            .map_err(|error| SecretTrouble::of_vault(&error));
        // What is missing depends on how the account signs in, and `sync` says so at length.
        // Saying "no credential stored" for an OAuth account reads as "find a password", which
        // is the one thing that will not work — the same contradiction, one line shorter. A
        // keyring that did not answer is neither: the credential may be there.
        let state = match read {
            Ok(()) => Readiness::Ready,
            Err(SecretTrouble::Unreachable(why)) => Readiness::KeyringUnreachable { why },
            Err(SecretTrouble::Absent) => match accounts.auth_of(&account) {
                Some(AuthPlan::OAuth { .. }) => Readiness::NotSignedIn,
                _ => Readiness::NoCredential,
            },
        };
        let syncs = folders
            .iter()
            .find(|(a, _)| *a == address)
            .map(|(_, paths)| paths.clone());
        out.push(Listed {
            address,
            description,
            syncing,
            state,
            syncs,
        });
    }
    Ok(out)
}

/// The account's default identity, as stored.
///
/// Read back rather than rebuilt so that re-running `account add` keeps whatever the user has
/// since put on it — a signature, a display name — instead of resetting it to the bare address.
async fn default_identity(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Option<Identity>, mail_store::StoreError> {
    Ok(mail_store::account::identities(reads, account)
        .await?
        .into_iter()
        .next())
}

/// The host mail arrives from, whichever protocol that is.
fn incoming_host(plan: &AccountPlan) -> Option<&str> {
    // A JMAP session is a URL, not a host; and a JMAP sign-in is HTTP authentication, which none
    // of the password warnings (all about IMAP app passwords) are about.
    plan.incoming.host()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support_tests::{now, pop3};
    use mail_store::testing::{self, Table};

    /// [`super::add`] with nothing in the environment and a store of secrets that is a test's.
    async fn add(
        store: &Store,
        address: &str,
        manual: Option<&mail_logic::account::Setup>,
        microsoft: bool,
        graph: bool,
        receive: crate::account::Receive,
    ) -> Result<Added, CoreError> {
        super::add(
            store,
            Requested {
                address,
                manual,
                microsoft,
                graph,
                receive,
            },
            &Environment::default(),
            &mail_auth::Vault::in_memory(),
            &ClientRegistry::default(),
            &|url| panic!("a sign-in asked for a browser: {url}"),
            now(),
        )
        .await
    }

    /// [`add`] of an address alone, over IMAP, with no client recorded.
    async fn add_address(store: &Store, address: &str) -> Result<Added, CoreError> {
        add(
            store,
            address,
            None,
            false,
            false,
            crate::account::Receive::Imap,
        )
        .await
    }

    /// The account at `address`, as stored.
    async fn stored(store: &Store, address: &str) -> mail_store::account::StoredAccount {
        let mut read = store.read().await.unwrap();
        mail_store::account::by_address(&mut read, address)
            .await
            .unwrap()
            .expect("the account")
    }

    /// Re-running `account add` is the documented way to supply a client id or a password —
    /// every message this program prints about a missing credential says to do exactly that.
    /// It used to fail on the second run with `UNIQUE constraint failed: accounts.address`,
    /// a raw SQLite error, leaving the account permanently half-configured and no command able
    /// to finish it. Advice that does not work when followed is worse than none.
    mod adding_an_account_that_is_already_here {
        use super::*;

        async fn id_of(store: &Store, address: &str) -> String {
            stored(store, address).await.id.to_string()
        }

        /// The account id is the keyring key. Minting a fresh one would orphan a credential the
        /// user had already stored, so a working account would silently stop working. And there
        /// is still exactly one of everything.
        #[tokio::test]
        async fn it_succeeds_says_so_and_keeps_the_one_account() {
            let (_dir, store) = testing::open().await;
            add_address(&store, "someone@gmail.com").await.unwrap();
            let first = id_of(&store, "someone@gmail.com").await;
            for _ in 0..2 {
                let out = add_address(&store, "someone@gmail.com")
                    .await
                    .expect("re-running is what every message tells the user to do");
                assert!(out.updated, "{out:?}");
                assert_eq!(out.address, "someone@gmail.com");
            }
            assert_eq!(first, id_of(&store, "someone@gmail.com").await);
            let accounts = testing::count(&store, Table::Account).await;
            let identities = testing::count(&store, Table::Identity).await;
            assert_eq!((accounts, identities), (1, 1));
        }

        /// A signature is set on the identity by a separate command, and re-running `account
        /// add` must not be the thing that quietly deletes it.
        #[tokio::test]
        async fn a_signature_already_set_survives() {
            let (_dir, store) = testing::open().await;
            add_address(&store, "someone@gmail.com").await.unwrap();
            let account = stored(&store, "someone@gmail.com").await.id;
            let mine = {
                let mut read = store.read().await.unwrap();
                mail_store::account::identities(&mut read, &account)
                    .await
                    .unwrap()
                    .remove(0)
            };
            let name = Address {
                name: Some("Ada".to_owned()),
                ..mine.from.clone()
            };
            let signature = Signature {
                id: SignatureId::generate(),
                identity: mine.id,
                name: "Work".to_owned(),
                html: None,
                text: "Ada, sent from mailo".to_owned(),
                new_mail: IsDefault::Default,
                replies: IsDefault::Default,
            };
            let mut write = store.write().await.unwrap();
            mail_store::account::update_identity(&mut write, mine.id, &name, None)
                .await
                .unwrap();
            mail_store::account::put_signature(&mut write, &signature)
                .await
                .unwrap();
            write.commit().await.unwrap();

            add_address(&store, "someone@gmail.com").await.unwrap();

            let kept = stored(&store, "someone@gmail.com")
                .await
                .plan
                .identities
                .remove(0);
            assert_eq!(kept.signature.as_deref(), Some("Ada, sent from mailo"));
            assert_eq!(kept.from.name.as_deref(), Some("Ada"));
        }
    }

    #[test]
    fn a_client_id_recorded_by_an_earlier_sign_in_is_used_again() {
        // Re-running `account add` to change how an account sends must not need the client id
        // dug back out of a portal: the first sign-in recorded it.
        let saved = clients::registry_of(vec![
            clients::entry(&OAuthIssuer::Microsoft, "recorded-client", None).unwrap(),
        ]);
        let none = Environment::default();
        let (client, typed) = client_for(&OAuthIssuer::Microsoft, &none, &saved).unwrap();
        assert_eq!(client.client_id, "recorded-client");
        assert!(!typed, "a recorded client is not recorded again");
        assert!(
            client_for(&OAuthIssuer::Google, &none, &ClientRegistry::default()).is_none(),
            "nothing recorded and nothing in the environment is no client"
        );
    }

    #[test]
    fn a_client_typed_in_the_environment_wins_and_is_remembered() {
        let saved = clients::registry_of(vec![
            clients::entry(&OAuthIssuer::Microsoft, "recorded-client", None).unwrap(),
        ]);
        let typed = Environment {
            oauth_client_id: Some("typed-client".to_owned()),
            ..Environment::default()
        };
        let (client, remember) = client_for(&OAuthIssuer::Microsoft, &typed, &saved).unwrap();
        assert_eq!(client.client_id, "typed-client");
        assert!(remember, "a typed client is recorded for renewing later");
        assert!(oauth_client(&OAuthIssuer::Google, &typed, &ClientRegistry::default()).is_some());
    }

    #[tokio::test]
    async fn an_unknown_domain_says_which_are_known() {
        let (_dir, store) = testing::open().await;
        let err = add_address(&store, "someone@example.test")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("gmail.com"), "{err}");
        assert!(
            matches!(
                err.remedy(),
                Some(mail_logic::remedy::Remedy::NameServers { .. })
            ),
            "and the step is to name the servers: {err}"
        );
    }

    #[tokio::test]
    async fn with_no_client_at_hand_an_oauth_account_says_how_to_supply_one() {
        // Rather than appearing configured and failing at first connect with something less
        // obvious. No client at hand is a registry without one, handed in on purpose here, and
        // no MAILO_OAUTH_CLIENT_ID: the useful thing then is the
        // exact command to run once they have one.
        let (_dir, store) = testing::open().await;
        let out = add_address(&store, "someone@gmail.com").await.unwrap();
        assert!(
            matches!(
                &out.outcome,
                Outcome::NeedsClientId {
                    issuer: OAuthIssuer::Google,
                    scopes,
                    route: MicrosoftRoute::Other,
                } if scopes.iter().any(|scope| scope == "https://mail.google.com/")
            ),
            "it should carry what the command line needs to print the command to re-run, and \
             the scopes: {out:?}"
        );
    }

    #[tokio::test]
    async fn a_password_account_names_the_login_it_resolved() {
        // Some servers log in with a student or staff number, not the address. Getting that
        // wrong is a failed authentication with no explanation, so the CLI says which name it
        // will use.
        let (_dir, store) = testing::open().await;
        let out = add(
            &store,
            "s1234567@example.edu",
            Some(&pop3(Some("s1234567"))),
            false,
            false,
            crate::account::Receive::Imap,
        )
        .await
        .unwrap();
        assert!(
            matches!(
                &out.outcome,
                Outcome::PasswordMissing { login, .. } if login == "s1234567"
            ),
            "the login is the one named: {out:?}"
        );
    }

    /// What a preset expects of a server is stored as never observed, so the first pass asks.
    ///
    /// Stamped with the moment of adding, a Microsoft 365 account kept the preset's empty folder
    /// roles for its first day — no Sent, no Drafts — and one added again lost the roles its
    /// server had already given.
    #[tokio::test]
    async fn an_added_accounts_capabilities_are_asked_for_on_the_first_pass() {
        let (_dir, store) = testing::open().await;
        let address = "someone@contoso.onmicrosoft.com";
        add_address(&store, address).await.unwrap();
        let id = stored(&store, address).await.id;
        let caps = crate::sync::caps_of(&store, id)
            .await
            .expect("capabilities stored");
        assert_eq!(caps.observed_at, jiff::Timestamp::UNIX_EPOCH);
        let expected = mail_domain::presets::microsoft_for(address, now()).expected_caps;
        assert_eq!(caps, super::unobserved(&expected), "nothing else changed");
    }

    /// A work or school Microsoft account is added reading and sending through Graph, signed in
    /// for Thunderbird's five Graph permissions; the address alone proves a tenant's.
    #[tokio::test]
    async fn an_organisations_microsoft_account_is_added_over_graph() {
        let (_dir, store) = testing::open().await;
        let address = "someone@contoso.onmicrosoft.com";
        let added = add_address(&store, address).await.unwrap();
        let plan = stored(&store, address).await.plan;
        assert_eq!(plan.incoming, Incoming::Graph);
        assert_eq!(plan.outgoing, Outgoing::Graph);
        let AuthPlan::OAuth { issuer, scopes } = &plan.auth else {
            panic!("{:?}", plan.auth)
        };
        assert_eq!(*issuer, OAuthIssuer::Microsoft);
        let mut scopes: Vec<&str> = scopes.iter().map(String::as_str).collect();
        scopes.sort_unstable();
        let mut graph: Vec<&str> = mail_domain::providers::graph()
            .scopes
            .iter()
            .map(String::as_str)
            .collect();
        graph.sort_unstable();
        assert_eq!(scopes, graph);
        // No client id here, so it waits for one, asking for those same scopes.
        let Outcome::NeedsClientId { scopes: asked, .. } = added.outcome else {
            panic!("{:?}", added.outcome)
        };
        assert_eq!(
            asked.len(),
            mail_domain::providers::graph().scopes.len(),
            "{asked:?}"
        );
    }

    /// An account already reading a Microsoft mailbox over IMAP keeps doing so when it is added
    /// again to sign in, though discovery now offers Graph: only asking for Graph moves it.
    #[tokio::test]
    async fn signing_an_imap_account_in_again_does_not_move_it_to_graph() {
        let (_dir, store) = testing::open().await;
        let address = "someone@contoso.onmicrosoft.com";
        let incoming = async || stored(&store, address).await.plan.incoming;
        let again = async |receive| {
            add(&store, address, None, false, false, receive)
                .await
                .unwrap()
        };
        add(
            &store,
            address,
            None,
            true,
            false,
            crate::account::Receive::Imap,
        )
        .await
        .unwrap();
        assert!(matches!(incoming().await, Incoming::Imap(_)));

        let id = again(crate::account::Receive::Usual).await.account;
        assert!(
            matches!(incoming().await, Incoming::Imap(_)),
            "moved unasked"
        );
        again(crate::account::Receive::Imap).await;
        assert!(
            matches!(incoming().await, Incoming::Imap(_)),
            "moved unasked"
        );

        let moved = add(
            &store,
            address,
            None,
            true,
            false,
            crate::account::Receive::Graph,
        )
        .await
        .unwrap();
        assert_eq!(incoming().await, Incoming::Graph, "asked for by name");
        assert_eq!(moved.account, id, "the same account");
    }
}
