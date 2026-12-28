//! `mailo sieve` and `mailo vacation`: rules and an away reply that run on the server.
//!
//! Rules run on the server only where it offers ManageSieve (RFC 5804) — see
//! [`mail_proto::sieve::endpoint`]. Gmail and Microsoft offer none, so on those accounts rules
//! run here.
//!
//! The vacation reply is kept where the account's server keeps one ([`away_server`]): in this
//! client's Sieve script beside the rules; in a JMAP account's `VacationResponse` (RFC 8621
//! §8), which the server sends itself, so a JMAP account's script carries no reply and the two
//! never both answer; or, for an account that reads through Microsoft Graph, in Exchange's
//! automatic replies. Gmail's is reached only through the Gmail API, which this client does not
//! use, so a Gmail account has none. A vacation reply this client sent itself would stop
//! whenever the laptop closed, so there is none of that either.

use crate::account::AccountError;
use crate::rules::RuleError;
use crate::runtime::Logged;
use mail_logic::rules::server::{
    AwayServer, away_server, instant, off_reaches_server, vacation_for,
};
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::runtime::RuntimeError;
use crate::runtime::sieve::{Pushed, SieveAuth};
use jiff::Timestamp;
use mail_auth::ClientRegistry;
use mail_auth::Credential;
use mail_domain::{AccountPlan, DateRange, Incoming, Vacation};
use mail_logic::accounts::Accounts;
use mail_proto::sieve::{
    Active, Places, SieveJob, SieveOutcome, Takeover, Unmappable, compile, endpoint,
};
use mail_store::{Reads, Store, StoreError};
use std::path::PathBuf;
use std::sync::Arc;

/// The name this client's script goes by on a server, and who the script says wrote it.
///
/// One name, owned by this client: a script with any other name was written by someone else,
/// and is never replaced, deactivated or deleted without being told to.
const SCRIPT_NAME: &str = "mailo";

/// What `mailo sieve …` asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SieveCmd {
    /// What the server runs, and how it compares with what this client would put there.
    Status { account: Option<String> },
    /// Compile the account's rules and vacation reply and install them.
    Push {
        account: Option<String>,
        /// `--replace-active`: switch off a script someone else made. Never without being told.
        takeover: Takeover,
    },
}

/// What `mailo vacation …` asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VacationCmd {
    Show {
        account: Option<String>,
    },
    On {
        account: Option<String>,
        subject: String,
        /// Read by `run`, not the parser.
        body_file: PathBuf,
        days: u16,
        /// `--from` and `--until`, as typed: a date, or a date and a time, in the reader's zone.
        from: Option<String>,
        until: Option<String>,
    },
    Off {
        account: Option<String>,
    },
}

/// A vacation reply as kept, and whether it is being sent now.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptVacation {
    pub address: String,
    pub vacation: Vacation,
    pub in_effect: bool,
}

/// What pushing to the server came to, after a change that was kept here either way: kept here
/// is not the same as running there.
#[derive(Debug)]
pub enum PushDone {
    Pushed {
        address: String,
        pushed: Pushed,
    },
    /// The reply was set where a JMAP or Graph server keeps one.
    Set {
        address: String,
        on: AwayServer,
    },
    /// The change is kept here; the server did not take it, for this reason.
    NotPushed(CoreError),
}

/// Whether the account's server has heard of a reply switched off here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerOff {
    /// Nothing is owed to it.
    Told,
    /// It may still be replying.
    NotYet,
}

/// What a vacation command did.
#[derive(Debug)]
pub enum VacationDone {
    Show {
        address: String,
        /// `None` when the account has no reply.
        vacation: Option<KeptVacation>,
        server: ServerOff,
    },
    On {
        kept: KeptVacation,
        pushed: PushDone,
    },
    Off {
        address: String,
        /// `None` when the server keeps no reply, or was never told of one.
        pushed: Option<PushDone>,
    },
}

/// Where the server's copy of this client's script stands against what would be installed now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptState {
    UpToDate,
    /// Nothing is installed and nothing would be.
    NothingToRun,
    OutOfDate,
}

/// One script on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptSeen {
    pub name: String,
    pub active: bool,
}

/// What the server runs, and how it compares with this client's rules.
#[derive(Debug, Clone, PartialEq)]
pub struct SieveStatus {
    pub address: String,
    pub host: String,
    pub port: u16,
    /// The server's own name for itself, when it gave one.
    pub implementation: Option<String>,
    pub extensions: Vec<String>,
    pub scripts: Vec<ScriptSeen>,
    pub script: ScriptState,
    /// Enabled rules left to this client, by name, with why.
    pub local_only: Vec<(String, Unmappable)>,
}

/// What a sieve command did.
#[derive(Debug)]
pub enum SieveDone {
    Pushed { address: String, pushed: Pushed },
    Status(SieveStatus),
}

impl crate::mail::RuleOps<'_> {
    /// Put the account's rules and vacation reply on its server, as `takeover` allows, and say
    /// what the server did. See [`pushed`].
    pub async fn push(
        &self,
        account: &mail_logic::accounts::Configured,
        takeover: Takeover,
    ) -> Result<Pushed, CoreError> {
        let mail = self.0;
        crate::sync::unpaused(&mail.roster().await?, &account.id)?;
        pushed(
            mail.store(),
            &mail.vault(),
            account,
            takeover,
            &mail.saved_clients(),
            mail.now(),
        )
        .await
    }

    /// A vacation command, and what it did.
    pub async fn run_vacation(&self, command: &VacationCmd) -> Result<VacationDone, CoreError> {
        let mail = self.0;
        run_vacation(
            mail.store(),
            &mail.roster().await?,
            mail.vault(),
            command,
            &mail.saved_clients(),
            mail.now(),
        )
        .await
    }

    /// A sieve command, and what it did.
    pub async fn run_sieve(&self, command: &SieveCmd) -> Result<SieveDone, CoreError> {
        let mail = self.0;
        run_sieve(
            mail.store(),
            &mail.roster().await?,
            &mail.vault(),
            command,
            &mail.saved_clients(),
            mail.now(),
        )
        .await
    }

    /// Put the account's kept vacation reply where its server keeps one: its Sieve script, its
    /// JMAP `VacationResponse`, or Exchange's automatic replies. See [`put_away`].
    pub async fn put_away(&self, account: &mail_logic::accounts::Configured) -> PushDone {
        let mail = self.0;
        let free = mail
            .roster()
            .await
            .and_then(|roster| crate::sync::unpaused(&roster, &account.id));
        if let Err(why) = free {
            return PushDone::NotPushed(why);
        }
        put_away(
            mail.store(),
            mail.vault(),
            account,
            &mail.saved_clients(),
            mail.now(),
        )
        .await
    }
}

/// The reply kept for the account, read in a snapshot of its own.
async fn vacation_of(
    store: &Store,
    account: &mail_domain::AccountId,
) -> Result<Option<Vacation>, StoreError> {
    let mut read = store.read().await?;
    mail_store::rule::vacation(&mut read, account).await
}

/// The reply the account keeps, or none, written in a transaction of its own.
async fn keep_vacation(
    store: &Store,
    account: &mail_domain::AccountId,
    vacation: Option<&Vacation>,
    now: Timestamp,
) -> Result<(), StoreError> {
    let mut write = store.write().await?;
    mail_store::rule::put_vacation(&mut write, account, vacation, now).await?;
    write.commit().await?;
    Ok(())
}

/// A vacation command over `store`, signing in through `secrets`.
pub async fn run_vacation(
    store: &Arc<Store>,
    accounts: &Accounts,
    secrets: mail_auth::Vault,
    command: &VacationCmd,
    saved: &ClientRegistry,
    now: Timestamp,
) -> Result<VacationDone, CoreError> {
    match command {
        VacationCmd::Show { account } => {
            let account = super::pick(accounts, account.as_deref())?;
            let server = match off_owed(store, &account).await? {
                true => ServerOff::NotYet,
                false => ServerOff::Told,
            };
            Ok(VacationDone::Show {
                vacation: vacation_of(store, &account.id)
                    .await?
                    .map(|v| kept(&account.address, v, now)),
                address: account.address,
                server,
            })
        }
        VacationCmd::On {
            account,
            subject,
            body_file,
            days,
            from,
            until,
        } => {
            let account = super::pick_reached(accounts, account.as_deref())?;
            // Refused before anything is kept: a reply nobody will send is worse than none,
            // because the user believes it is going out.
            away_server(&account.plan).map_err(|why| {
                CoreError::from(RuleError::NoSieve {
                    address: account.address.clone(),
                    why,
                })
            })?;
            let body = std::fs::read_to_string(body_file).map_err(CoreError::at(body_file))?;
            let during = DateRange {
                from: from
                    .as_deref()
                    .map(|t| instant(t, &jiff::tz::TimeZone::system()))
                    .transpose()?,
                to: until
                    .as_deref()
                    .map(|t| instant(t, &jiff::tz::TimeZone::system()))
                    .transpose()?,
            };
            if let (Some(a), Some(b)) = (during.from, during.to)
                && b <= a
            {
                return Err(CoreError::from(RuleError::EndBeforeStart));
            }
            let vacation = vacation_for(&account, subject, &body, *days, during);
            keep_vacation(store, &account.id, Some(&vacation), now).await?;
            let kept = kept(&account.address, vacation, now);
            let pushed = put_away(store, secrets, &account, saved, now).await;
            Ok(VacationDone::On { kept, pushed })
        }
        VacationCmd::Off { account } => {
            let account = super::pick_reached(accounts, account.as_deref())?;
            keep_vacation(store, &account.id, None, now).await?;
            // Off says nothing to a server that was never told: a reply set elsewhere stays.
            let pushed = if off_owed(store, &account).await? {
                Some(put_away(store, secrets, &account, saved, now).await)
            } else {
                None
            };
            Ok(VacationDone::Off {
                address: account.address,
                pushed,
            })
        }
    }
}

/// Whether the account's server keeps a reply and has not heard that the one kept here was
/// switched off.
async fn off_owed(
    store: &Store,
    account: &mail_logic::accounts::Configured,
) -> Result<bool, StoreError> {
    let mut read = store.read().await?;
    let unsent = mail_store::away::off_unsent(&mut read, &account.id).await?;
    Ok(off_reaches_server(
        unsent,
        away_server(&account.plan).is_ok(),
    ))
}

/// Tell the account's server of a reply switched off here that it has not heard of. What a pass
/// does, so a reply switched off offline does not go on being sent.
pub(crate) async fn send_owed_off(
    store: &Arc<Store>,
    secrets: mail_auth::Vault,
    account: &mail_logic::accounts::Configured,
    saved: &ClientRegistry,
    now: Timestamp,
) {
    let owed = off_owed(store, account)
        .await
        .or_log("whether a reply switched off was sent could not be read");
    if owed != Some(true) {
        return;
    }
    if let PushDone::NotPushed(why) = put_away(store, secrets, account, saved, now).await {
        log::warn!(
            "{}: the reply switched off here is still on the server: {why}",
            account.address
        );
    }
}

/// Note that the server now sends no reply of this client's. Failing to note it only has it told
/// again.
async fn off_heard(store: &Store, account: &mail_domain::AccountId) {
    let heard = async {
        let mut write = store.write().await?;
        mail_store::away::off_sent(&mut write, account).await?;
        write.commit().await
    };
    heard
        .await
        .or_log("that the server heard the reply is off could not be kept");
}

/// Put the account's kept reply where its server keeps one, saying so either way: in its Sieve
/// script with the rules, or set where a JMAP or Graph server keeps it ([`set_away`]).
pub async fn put_away(
    store: &Arc<Store>,
    secrets: mail_auth::Vault,
    account: &mail_logic::accounts::Configured,
    saved: &ClientRegistry,
    now: Timestamp,
) -> PushDone {
    let set = |on, done: Result<(), CoreError>| match done {
        Ok(()) => PushDone::Set {
            address: account.address.clone(),
            on,
        },
        Err(why) => PushDone::NotPushed(why),
    };
    match away_server(&account.plan) {
        Ok(AwayServer::Jmap) => {
            let done = set_jmap(store, &secrets, account, saved, now).await;
            if done.is_ok() && script_may_answer(&account.plan) {
                // A reply this account kept in its Sieve script before the server kept it
                // itself would go on answering beside the new one, and a reply switched off here
                // would go on answering after: the script is written again without it. A server
                // with no ManageSieve has no script to scrub, and says so by refusing the
                // connection, which is not a reason to call the reply not set.
                if let Err(why) =
                    pushed(store, &secrets, account, Takeover::Refuse, saved, now).await
                {
                    log::debug!(
                        "{}: the Sieve script was not rewritten: {why}",
                        account.address
                    );
                }
            }
            set(AwayServer::Jmap, done)
        }
        Ok(AwayServer::Graph) => set(
            AwayServer::Graph,
            set_graph(store, &secrets, account, saved, now).await,
        ),
        // An account with no server to keep one has nothing to push to, and the push says why.
        Ok(AwayServer::Sieve) | Err(_) => {
            push_now(store, &secrets, account, Takeover::Refuse, saved, now).await
        }
    }
}

/// Whether a JMAP account's server may hold a Sieve script from before it kept the reply itself:
/// one a ManageSieve endpoint could be asked for ([`endpoint`]).
fn script_may_answer(plan: &AccountPlan) -> bool {
    matches!(plan.incoming, Incoming::Jmap { .. }) && endpoint(plan).is_ok()
}

/// Why a vacation reply was not set on a server that keeps it.
fn not_set(e: RuntimeError) -> CoreError {
    CoreError::from(e)
}

/// Make the account's `VacationResponse` the reply kept here, or switch it off when none is.
async fn set_jmap(
    store: &Arc<Store>,
    secrets: &mail_auth::Vault,
    account: &mail_logic::accounts::Configured,
    saved: &ClientRegistry,
    now: Timestamp,
) -> Result<(), CoreError> {
    let vacation = vacation_of(store, &account.id).await?;
    let credential = signed_in(account, secrets, saved, now).await?;
    let mut engine = crate::runtime::JmapEngine::new(
        account.id.clone(),
        account.plan.clone(),
        store.clone(),
        Arc::new(mail_auth::Held::new(credential)),
    )?;
    engine
        .set_vacation(vacation.as_ref())
        .await
        .map_err(not_set)?;
    if vacation.is_none() {
        off_heard(store, &account.id).await;
    }
    Ok(())
}

/// Make the mailbox's automatic replies the reply kept here, or switch them off when none is.
async fn set_graph(
    store: &Store,
    secrets: &mail_auth::Vault,
    account: &mail_logic::accounts::Configured,
    saved: &ClientRegistry,
    now: Timestamp,
) -> Result<(), CoreError> {
    let vacation = vacation_of(store, &account.id).await?;
    crate::runtime::graph::set_replies(
        account.id.clone(),
        &account.plan,
        account.caps.clone(),
        vacation.as_ref(),
        saved,
        secrets,
        now,
    )
    .await
    .map_err(not_set)?;
    if vacation.is_none() {
        off_heard(store, &account.id).await;
    }
    Ok(())
}

/// Push after a change, saying so either way: kept here is not the same as running there.
async fn push_now(
    store: &Store,
    secrets: &mail_auth::Vault,
    account: &mail_logic::accounts::Configured,
    takeover: Takeover,
    saved: &ClientRegistry,
    now: Timestamp,
) -> PushDone {
    match pushed(store, secrets, account, takeover, saved, now).await {
        Ok(pushed) => PushDone::Pushed {
            address: account.address.clone(),
            pushed,
        },
        Err(why) => PushDone::NotPushed(why),
    }
}

fn kept(address: &str, vacation: Vacation, now: Timestamp) -> KeptVacation {
    KeptVacation {
        address: address.to_owned(),
        in_effect: vacation.active_at(now),
        vacation,
    }
}

/// A sieve command over `store`, signing in through `secrets`.
pub async fn run_sieve(
    store: &Store,
    accounts: &Accounts,
    secrets: &mail_auth::Vault,
    command: &SieveCmd,
    saved: &ClientRegistry,
    now: Timestamp,
) -> Result<SieveDone, CoreError> {
    match command {
        SieveCmd::Push { account, takeover } => {
            let account = super::pick_reached(accounts, account.as_deref())?;
            let pushed = pushed(store, secrets, &account, *takeover, saved, now).await?;
            Ok(SieveDone::Pushed {
                address: account.address,
                pushed,
            })
        }
        SieveCmd::Status { account } => {
            let account = super::pick_reached(accounts, account.as_deref())?;
            status(store, secrets, &account, saved, now)
                .await
                .map(SieveDone::Status)
        }
    }
}

/// The account's own sign-in: the server's ManageSieve takes the same credential as its mail.
async fn auth(
    account: &mail_logic::accounts::Configured,
    secrets: &mail_auth::Vault,
    saved: &ClientRegistry,
    now: Timestamp,
) -> Result<SieveAuth, CoreError> {
    let credential = signed_in(account, secrets, saved, now).await?;
    let credential = credential.session().map_err(|_| {
        CoreError::from(AccountError::NotASignIn {
            address: account.address.clone(),
        })
    })?;
    Ok(SieveAuth {
        username: account.plan.username(),
        credential,
        script_name: SCRIPT_NAME.to_owned(),
    })
}

/// The account's incoming credential as it can be presented now: an OAuth token past its life is
/// renewed first.
async fn signed_in(
    account: &mail_logic::accounts::Configured,
    secrets: &mail_auth::Vault,
    saved: &ClientRegistry,
    now: Timestamp,
) -> Result<Credential, CoreError> {
    let stored: Credential = secrets
        .get(&mail_auth::Entry::new(
            &account.id,
            mail_auth::Slot::IncomingPassword,
        ))
        .await
        .map_err(|e| {
            CoreError::unread_credential(
                &account.address,
                &account.plan.auth,
                mail_auth::SecretTrouble::of_vault(&e),
            )
        })?;
    crate::sync::renewed(account, stored, secrets, saved, now).await
}

/// Compile the account's rules and vacation reply and install them, with the account's own
/// sign-in, returning what the server did rather than words about it: the window says it its
/// own way. What a sieve push runs, over the secret store it is given.
pub async fn pushed(
    store: &Store,
    secrets: &mail_auth::Vault,
    account: &mail_logic::accounts::Configured,
    takeover: Takeover,
    saved: &ClientRegistry,
    now: Timestamp,
) -> Result<Pushed, CoreError> {
    let at = endpoint(&account.plan).map_err(|why| {
        CoreError::from(RuleError::NoSieve {
            address: account.address.clone(),
            why,
        })
    })?;
    let (rules, vacation) = {
        let mut read = store.read().await?;
        (
            mail_store::rule::list(&mut read, &account.id).await?,
            scripted_vacation(&mut read, account).await?,
        )
    };
    let places = Places::from_caps(&account.caps);
    let auth = auth(account, secrets, saved, now).await?;
    let cancel = CancellationToken::new();
    // A script without the reply, or one not active beside another, leaves none of this client's
    // being sent. A JMAP or Graph account's reply is not in its script, so says nothing.
    let takes_off = away_server(&account.plan) == Ok(AwayServer::Sieve) && vacation.is_none();
    let pushed = crate::runtime::sieve::push(
        &at,
        &auth,
        crate::runtime::sieve::Wanted {
            rules: &rules,
            vacation: vacation.as_ref(),
            places: &places,
        },
        takeover,
        now,
        &cancel,
    )
    .await
    .map_err(CoreError::from)?;
    if takes_off {
        off_heard(store, &account.id).await;
    }
    Ok(pushed)
}

/// The reply the account's Sieve script carries: the kept one, unless the server keeps the reply
/// elsewhere ([`away_server`]), where a second copy in the script would answer twice.
async fn scripted_vacation(
    reads: &mut impl Reads,
    account: &mail_logic::accounts::Configured,
) -> Result<Option<Vacation>, StoreError> {
    if away_server(&account.plan) != Ok(AwayServer::Sieve) {
        return Ok(None);
    }
    mail_store::rule::vacation(reads, &account.id).await
}

async fn status(
    store: &Store,
    secrets: &mail_auth::Vault,
    account: &mail_logic::accounts::Configured,
    saved: &ClientRegistry,
    now: Timestamp,
) -> Result<SieveStatus, CoreError> {
    let at = endpoint(&account.plan).map_err(|why| {
        CoreError::from(RuleError::NoSieve {
            address: account.address.clone(),
            why,
        })
    })?;
    let auth = auth(account, secrets, saved, now).await?;
    let cancel = CancellationToken::new();
    let outcome = crate::runtime::sieve::manage(&at, &auth, SieveJob::Status, &cancel).await?;
    let SieveOutcome::Status {
        caps,
        scripts,
        ours,
    } = outcome
    else {
        return Err(CoreError::from(RuleError::StatusExpected));
    };
    let scripts = scripts
        .iter()
        .map(|script| ScriptSeen {
            name: script.name.clone(),
            active: script.active == Active::Yes,
        })
        .collect();
    let (rules, vacation) = {
        let mut read = store.read().await?;
        (
            mail_store::rule::list(&mut read, &account.id).await?,
            scripted_vacation(&mut read, account).await?,
        )
    };
    let compiled = compile(
        &rules,
        vacation.as_ref(),
        &caps.sieve,
        &Places::from_caps(&account.caps),
        SCRIPT_NAME,
        now,
    );
    let script = match (&ours, compiled.is_empty()) {
        (Some(held), _) if *held == compiled.script => ScriptState::UpToDate,
        (None, true) => ScriptState::NothingToRun,
        (Some(_), _) | (None, false) => ScriptState::OutOfDate,
    };
    Ok(SieveStatus {
        address: account.address.clone(),
        host: at.host.clone(),
        port: at.port,
        implementation: caps.implementation,
        extensions: caps.sieve,
        scripts,
        script,
        local_only: compiled.local_only,
    })
}

#[cfg(test)]
mod off_tests {
    use super::{off_reaches_server, script_may_answer};
    use mail_domain::{
        AccountPlan, AuthPlan, Endpoint, HttpAuth, Incoming, Outgoing, SaslMech, Tls, Username,
    };

    fn plan(incoming: Incoming) -> AccountPlan {
        AccountPlan {
            address: "ada@example.test".to_owned(),
            incoming,
            outgoing: Outgoing::Nowhere,
            auth: AuthPlan::Password {
                username: Username::SameAsAddress,
                sasl: vec![SaslMech::Plain],
            },
            identities: Vec::new(),
        }
    }

    #[test]
    fn a_jmap_accounts_old_sieve_script_is_rewritten_when_a_server_could_hold_one() {
        let jmap = |session: &str| Incoming::Jmap {
            session: session.parse().unwrap(),
            auth: HttpAuth::Basic,
        };
        assert!(script_may_answer(&plan(jmap(
            "https://mail.example.test/.well-known/jmap"
        ))));
        assert!(
            !script_may_answer(&plan(jmap("data:,no-host"))),
            "no host to ask"
        );
        assert!(
            !script_may_answer(&plan(Incoming::Imap(Endpoint {
                host: "imap.example.test".to_owned(),
                port: 993,
                tls: Tls::Implicit,
            }))),
            "an IMAP account's script is the one its reply is set in"
        );
    }

    #[test]
    fn off_is_said_to_the_server_only_while_it_is_owed() {
        assert!(off_reaches_server(true, true));
        assert!(
            !off_reaches_server(false, true),
            "a reply set elsewhere stays, and one already heard of is not said again"
        );
        assert!(!off_reaches_server(true, false));
    }
}
