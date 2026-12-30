//! One sync pass, from stored configuration to a real connection.
//!
//! This is where everything meets: the preset that configured the account, the credential in the
//! keyring, the backend that speaks the protocol, and the store that keeps the result. It is
//! also where the application's async work starts: every entry point is `async`, awaited on the
//! runtime the front-end owns.

use crate::account::AccountError;
pub use crate::notify::Announce;
use mail_logic::accounts::Configured;
use tokio_util::sync::CancellationToken;
pub mod due;
pub mod error;
pub mod fresh;
pub mod graph_push;
pub mod live;
pub mod report;
pub mod watcher;

pub use error::{PassError, SyncError};

mod access;
mod body;
mod driven;
mod quota;
mod run;
mod search;

use crate::error::{CoreError, Logged};
use crate::mail::Mail;
use crate::runtime::ImapEngine;
use crate::runtime::RuntimeError;
use crate::runtime::SyncReport;
use crate::runtime::courier::PartBudget;
use access::{Pass, access};
use driven::Driven;
use mail_auth::Credential;
use mail_auth::tokens::{self, Now};
use mail_auth::{ClientRegistry, Held, OAuthTokens, TokenSource, clients};
use mail_backends::socket::Smtp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Accounts;
use mail_net::time::Clock;
use mail_proto::backend::{Authenticate, ImapBackend};
use mail_proto::{ImapAuth, ImapCommand, ImapSession};
use mail_store::{Reads, Store, StoreError, account};
use report::{Done, Emit, Hooks, PassEnd, PassFailure, Progress};
use run::Run;
use std::sync::Arc;

/// What the server was last observed to support, for one account.
///
/// `None` when nothing has connected yet, which the caller must treat as "assume nothing" rather
/// than as an error: the window can be opened before the first sync, and refusing to act at all
/// would be worse than acting locally.
pub async fn caps_of(store: &Store, id: AccountId) -> Option<AccountCaps> {
    capabilities(store, &id)
        .await
        .or_log("the account's capabilities could not be read")
        .flatten()
}

async fn capabilities(store: &Store, id: &AccountId) -> Result<Option<AccountCaps>, StoreError> {
    let mut read = store.read().await?;
    account::caps(&mut read, id).await
}

/// The accounts a pass can be run for, in the order they were added: those something has
/// connected for.
pub(crate) fn connected(accounts: &Accounts) -> Vec<Configured> {
    accounts.iter().filter_map(Configured::of).collect()
}

/// The account `id`, as a pass runs it.
pub(crate) fn connected_one(accounts: &Accounts, id: &AccountId) -> Option<Configured> {
    accounts.get(id).and_then(Configured::of)
}

/// The account `id`, to connect to its server for now. Refused for a paused one, which nothing
/// connects for until it is resumed, and for one that is not there or whose row will not read
/// ([`crate::gather::unreadable`]).
pub(crate) async fn reached(
    store: &Store,
    accounts: &Accounts,
    id: &AccountId,
) -> Result<Configured, CoreError> {
    unpaused(accounts, id)?;
    match connected_one(accounts, id) {
        Some(account) => Ok(account),
        None => Err(crate::gather::unreadable(store, id)
            .await
            .unwrap_or_else(|| AccountError::Gone.into())),
    }
}

/// Refused for a paused account, which nothing connects for until it is resumed.
pub(crate) fn unpaused(accounts: &Accounts, id: &AccountId) -> Result<(), CoreError> {
    match accounts.get(id) {
        Some(account) if account.paused => Err(CoreError::from(AccountError::Paused {
            address: account.address.clone(),
        })),
        _ => Ok(()),
    }
}

/// A pass's classified failure as the error of a call that has no use for the classification.
fn pass_error(failure: PassFailure) -> CoreError {
    CoreError::from(SyncError::Pass {
        retry: failure.retry,
        error: failure.error,
    })
}

/// How often a background sync should run, from the accounts' own capabilities.
///
/// The shortest interval any account asks for, so an account that wants IDLE-like freshness is
/// not held to another's hourly poll. Five minutes when nothing says otherwise, which is what
/// every preset in the table already carries.
pub fn poll_interval(accounts: &Accounts) -> std::time::Duration {
    accounts
        .poll_interval()
        .unwrap_or(std::time::Duration::from_secs(300))
}

/// The remedy for an account that must sign in, again or for the first time: a pass that ended in
/// [`Retry::NeedsReauth`] says so, and this says how that account signs in. An address the store
/// does not know, or a plan it cannot read, is asked to sign in without saying how.
pub fn sign_in_remedy(accounts: &Accounts, address: &str) -> mail_logic::remedy::Remedy {
    let with = accounts
        .by_address(address)
        .map_or(mail_logic::remedy::SignInWith::Unknown, |account| {
            mail_logic::remedy::SignInWith::of(&account.plan.auth)
        });
    mail_logic::remedy::Remedy::SignIn {
        address: address.to_owned(),
        with,
    }
}

async fn stored_accounts(store: &Store) -> Result<Vec<account::StoredAccount>, StoreError> {
    let mut read = store.read().await?;
    account::list(&mut read).await
}

/// The accounts that keep their mail on this computer ([`Incoming::Local`]), read from the store
/// alone. For the actions and the composer, which decide one account at a time and are given no
/// [`Accounts`] yet; the one action path takes them from its snapshot.
pub async fn local_accounts(store: &Store) -> Vec<AccountId> {
    stored_accounts(store)
        .await
        .or_log_default("the accounts could not be read")
        .into_iter()
        .filter(|stored| !stored.plan.incoming.caps().has_server)
        .map(|stored| stored.id)
        .collect()
}

impl crate::mail::SyncOps<'_> {
    /// Sync every configured account that has a credential, how each ended kept as data.
    ///
    /// Accounts without one end as [`PassEnd::Failed`] rather than failing the run: having one
    /// account that needs attention should not stop the others from fetching mail. An account with
    /// nothing to sync has no entry, so a run over no accounts is an empty list, and what to say of
    /// that is for the caller.
    pub async fn run(&self, hooks: Hooks) -> Result<Vec<PassEnd>, CoreError> {
        let mail = self.0;
        // The registry is read once per run rather than once per account: it is deployment
        // configuration, and an edit halfway through a run producing two different client ids is
        // not a behaviour worth having.
        let registry = mail.clients()?;
        let accounts = pick(&mail.roster().await?, &|_| true);
        pass_over(mail, &registry, Mode::Once, accounts, hooks).await
    }

    /// Download one attachment a sync left on the server, and record it as held.
    pub async fn fetch_part(
        &self,
        message: mail_domain::MessageId,
        section: &mail_domain::Section,
    ) -> Result<(), CoreError> {
        let mail = self.0;
        let registry = mail.clients()?;
        let accounts = mail.roster().await?;
        let (store, secrets, now) = (mail.store(), mail.vault(), mail.now());
        let mut read = store.read().await?;
        let owner = mail_store::message::get(&mut read, message)
            .await?
            .ok_or(StoreError::NotFound { what: "message" })?
            .record
            .account;
        drop(read);
        let account = reached(store, &accounts, &owner).await?;
        if !account.plan.incoming.caps().writes_mailboxes {
            return Err(CoreError::from(AccountError::OnlyImapLeavesAttachments));
        }
        let cancel = CancellationToken::new();
        let run = Run {
            store,
            secrets,
            registry: &registry,
            now,
            account: &account,
            wanted: Default::default(),
        };
        let mut engine = access::imap::signed_engine(&run, Mode::Once)
            .await
            .map_err(pass_error)?;
        engine
            .fetch_part(message, section, &cancel)
            .await
            .map(|_| ())
            .map_err(CoreError::from)
    }

    /// Run one IMAP account's outbox now, and nothing else: no fetch, no flag sweep.
    ///
    /// What `mailo import --to-mailbox` runs after queueing its uploads, so they go while the user
    /// is watching rather than at the next sync.
    pub async fn drain(&self, account: AccountId) -> Result<SyncReport, CoreError> {
        let mail = self.0;
        let registry = mail.clients()?;
        let accounts = mail.roster().await?;
        let (store, secrets, now) = (mail.store(), mail.vault(), mail.now());
        let account = reached(store, &accounts, &account).await?;
        if !account.plan.incoming.caps().writes_mailboxes {
            return Err(CoreError::from(AccountError::NotImap {
                address: account.address.clone(),
            }));
        }
        let cancel = CancellationToken::new();
        let run = Run {
            store,
            secrets,
            registry: &registry,
            now,
            account: &account,
            wanted: Default::default(),
        };
        let mut engine = access::imap::signed_engine(&run, Mode::Once)
            .await
            .map_err(pass_error)?;
        Ok(engine.drain_outbox(&cancel, now).await?)
    }

    /// Fetch one folder now.
    ///
    /// For a folder the window opens that no pass fetches — one the user does not follow — so its
    /// mail is there to list without waiting for the next pass. A followed folder is fetched by
    /// every pass anyway, and asking again here is harmless: what is already held is not fetched
    /// twice. List it afterwards with `Filter::InFolder`.
    ///
    /// How the fetch ended is the return, as one account's pass does ([`PassEnd`]); it is never
    /// `Cancelled`, because nothing holds a signal to cancel it with. An `Err` is a request there
    /// is nothing to fetch for: POP3, which has one mailbox and fetches it every pass, and an
    /// account whose folders are labels, where a folder's mail is the mail with that label and
    /// arrives with it.
    pub async fn folder_now(
        &self,
        id: AccountId,
        path: &str,
        wanted: crate::runtime::wanted::Wanted,
    ) -> Result<PassEnd, CoreError> {
        let mail = self.0;
        let registry = mail.clients()?;
        let accounts = mail.roster().await?;
        let (store, secrets, now) = (mail.store(), mail.vault(), mail.now());
        let account = reached(store, &accounts, &id).await?;
        let access = access(&account.plan.incoming);
        let run = Run {
            store,
            secrets,
            registry: &registry,
            now,
            account: &account,
            wanted,
        };
        if !account.plan.incoming.caps().folder_tree {
            // Not a pass that failed: a request there is nothing to fetch for.
            return Err(pass_error(access::refusal(&run, "fetch one folder")));
        }
        if account.caps.labels == ServerLabels::Supported {
            return Err(CoreError::from(AccountError::FoldersAreLabels {
                address: account.address,
            }));
        }
        let done = access.folder_now(&run, path).await;
        Ok(ended(&account, done, None))
    }
}

/// The accounts a run is to sync, each as the person syncs it.
pub(crate) fn pick(accounts: &Accounts, due: &dyn Fn(AccountId) -> bool) -> Vec<Configured> {
    // An account that keeps its mail here has no server: nothing to fetch, nothing to drain,
    // and no credential to ask the keyring for. Left out rather than reported, because a line
    // saying so on every pass would be noise about something that is working as intended.
    accounts
        .syncing()
        .filter(|account| due(account.id.clone()))
        .filter_map(Configured::of)
        .collect()
}

/// One pass over `accounts`, concurrently, each ended as a [`PassEnd`].
async fn pass_over(
    mail: &Mail,
    registry: &ClientRegistry,
    mode: Mode,
    accounts: Vec<Configured>,
    hooks: Hooks,
) -> Result<Vec<PassEnd>, CoreError> {
    // What time it was when the pass was asked for, which the sweep below is judged by.
    let asked_at = mail.now();
    let (store, secrets) = (mail.store(), mail.vault());
    // The pass's own start, when its caller counted one: a window's pass is the window's time.
    let now = hooks.now.unwrap_or(asked_at);
    // Before anything is connected to: what a process that ended mid-send left needs no server.
    crate::runtime::sending::recover(store, now)
        .await
        .or_log("what an earlier run was sending could not be settled");
    // Asked for by a person, a pass takes up what they are still writing, as it is.
    if hooks.look == crate::runtime::pass::Look::Everything {
        let hastened = async {
            let mut write = store.write().await?;
            for account in &accounts {
                mail_store::outbox::hasten_uploads(&mut write, &account.id, now).await?;
            }
            write.commit().await
        };
        hastened
            .await
            .or_log("the drafts waiting to go up could not be sent now");
    }
    // All the accounts at once.
    //
    // Accounts are independent by construction: `AccountId` partitions every table, and two
    // accounts are two conversations with two different servers. Run one after another, a pass
    // spends the *sum* of their waiting, and almost all of a pass is waiting — so a slow Gmail
    // backfill would hold up another account's poll that had nothing to do with it.
    //
    // Concurrent rather than parallel, and deliberately: these futures are joined, not spawned,
    // so they share one thread and interleave at their `await` points. What overlaps is the
    // network, which is where the time goes. Spawning would need `'static` and would buy only
    // the few milliseconds of SQLite in between — and the store is one connection behind a
    // mutex, so those milliseconds cannot overlap anyway.
    //
    // Nothing here needs a rate limiter. Throttling is a within-account question — one server,
    // several connections — and this is one connection each to servers that have never heard of
    // each other.
    //
    // Ended in the order the accounts are configured, which `join_all` preserves. A pass that
    // listed its accounts in whatever order they happened to finish would read differently
    // between runs for no reason the user could see.
    let ends = futures_util::future::join_all(accounts.iter().map(|account| async {
        let run = Run {
            store,
            secrets: secrets.clone(),
            registry,
            now,
            account,
            wanted: hooks.wanted.clone(),
        };
        let result = one(&run, mode, &hooks).await;
        // A server that could be reached is told of a reply switched off while it could not.
        // Cancelling the account's pass ends this too; uncancelled, a silent server is given up
        // on by each request's own timeout (`mail_net::http` for JMAP and Graph,
        // `mail_backends::socket::drive::QUIET` for ManageSieve).
        if result.is_ok() {
            // An account handed no signal is cancelled by nothing, as its pass is.
            let cancel = hooks.cancel.get(&account.id).cloned().unwrap_or_default();
            cancel
                .run_until_cancelled(crate::rules::server::send_owed_off(
                    store,
                    secrets.clone(),
                    account,
                    registry,
                    now,
                ))
                .await;
        }
        let end = ended(account, result, hooks.cancel.get(&account.id).cloned());
        remember(store, &end, now).await;
        end
    }))
    .await;
    // Once the pass is over rather than after each account: a pass can write a great deal, and
    // this is the moment its log is no longer being added to. Passive, so a window reading
    // beside it is never waited on. Logged and no more: the log only stays larger until the next.
    store
        .checkpoint(mail_store::Checkpoint::Passive)
        .await
        .or_log("the log could not be folded back after a pass");
    sweep_blobs_later(mail, asked_at);
    Ok(ends)
}

/// Take back the stored bytes nothing names any more, if a day has gone by since anyone did.
///
/// After a pass because that is when the database has just been written to and is about to be
/// quiet, and on a thread of its own because it reads every table, which is no work for the
/// threads the network waits on, let alone the window's. Not waited for: a pass is not over any
/// later for it, and a sweep that did not finish is found again by the next. The time is the
/// one the pass was asked at, not the pass's own start, because the rows it judges by are stamped
/// by the clock.
fn sweep_blobs_later(mail: &Mail, now: jiff::Timestamp) {
    let store = Arc::clone(mail.store());
    mail.background().start(mail.runtime(), async move |stop| {
        // Told to end, it is dropped where it is: the next pass sweeps what is left.
        if let Some(swept) = stop
            .run_until_cancelled(mail_store::blob::sweep_daily(&store, now))
            .await
        {
            swept.or_log("the stored bytes nothing names could not be swept");
        }
    });
}

/// How long a kept pass outcome is left as it is when the next pass ends the same way. Only the
/// freshness a window shows reads it, and a minute's difference is not one a person can see.
const KEPT_FOR: jiff::SignedDuration = jiff::SignedDuration::from_mins(1);

/// Whether `end`, ending a pass that began at `at`, says something the `stored` record does not:
/// a different outcome, or the same one the record has held for [`KEPT_FOR`]. A pass that finds
/// nothing is the common one, and writing it every time would tell every reader of the accounts
/// of a change that is not one.
fn worth_keeping(stored: &account::Passes, end: &PassEnd, at: jiff::Timestamp) -> bool {
    let recent = |kept: jiff::Timestamp| at.duration_since(kept) < KEPT_FOR;
    match end {
        PassEnd::Finished(_) => {
            stored.failed.is_some() || stored.finished.is_none_or(|kept| !recent(kept))
        }
        PassEnd::Failed { error, .. } => stored
            .failed
            .as_ref()
            .is_none_or(|failed| failed.why != error.to_string() || !recent(failed.at)),
        PassEnd::Cancelled { .. } => false,
    }
}

/// Keep how `end` went, so a window opened later can tell an account that is quiet from one
/// that has not been fetched in days ([`fresh`]). `at` is when the pass began: its mail is as
/// current as that. A cancelled pass says nothing either way and is not kept, and one that ended
/// as the record already says is kept again only once the record is [`KEPT_FOR`] old.
async fn remember(store: &Store, end: &PassEnd, at: jiff::Timestamp) {
    let account = match end {
        PassEnd::Finished(report) => report.account.clone(),
        PassEnd::Failed { account, .. } | PassEnd::Cancelled { account, .. } => account.clone(),
    };
    // A record that cannot be read is written over: the write is the way to get a good one.
    let read_back = async {
        let mut read = store.read().await?;
        account::passes(&mut read, &account).await
    }
    .await;
    let stored = read_back
        .or_log_default("how the last pass ended could not be read")
        // an account with no record has not had a pass
        .unwrap_or_default();
    if !worth_keeping(&stored, end, at) {
        return;
    }
    let kept = async {
        let mut write = store.write().await?;
        match end {
            PassEnd::Finished(report) => {
                account::pass_finished(&mut write, &report.account, at).await?;
            }
            PassEnd::Failed { account, error, .. } => {
                account::pass_failed(&mut write, account, at, &error.to_string()).await?;
            }
            PassEnd::Cancelled { .. } => return Ok(()),
        }
        write.commit().await?;
        Ok::<_, StoreError>(())
    }
    .await;
    // Logged and no more: the pass has ended either way, and only the record of it is lost.
    kept.or_log("how a pass ended could not be kept");
}

/// How an account's pass ended, given what it returned and the signal it was given.
fn ended(
    account: &Configured,
    result: Result<Done, PassFailure>,
    cancel: Option<CancellationToken>,
) -> PassEnd {
    match result {
        Ok(done) => PassEnd::Finished(done.of(account)),
        Err(PassFailure {
            retry: Retry::Fatal,
            ..
        }) if cancel.is_some_and(|signal| signal.is_cancelled()) => PassEnd::Cancelled {
            account: account.id.clone(),
            address: account.address.clone(),
        },
        Err(PassFailure {
            retry,
            pause,
            refused,
            error,
        }) => PassEnd::Failed {
            account: account.id.clone(),
            address: account.address.clone(),
            retry,
            error,
            pause,
            // Refused the protocol, an account set up another way may be served.
            offer: refused.and_then(|_| crate::account::graph_offer(&account.plan)),
        },
    }
}

/// The credential to authenticate with, renewed first if it is an OAuth one that has expired.
///
/// An access token lasts about an hour. Nothing did this: the stored value went straight to the
/// backend, so an OAuth account fetched mail until its first token expired and then failed on
/// every pass afterwards with an authentication error — while the refresh token that would have
/// fixed it sat unused in the same keyring entry.
pub(crate) async fn renewed(
    account: &Configured,
    credential: Credential,
    secrets: &mail_auth::Vault,
    registry: &ClientRegistry,
    now: jiff::Timestamp,
) -> Result<Credential, CoreError> {
    renewed_typed(account, credential, secrets, registry, now)
        .await
        .map_err(pass_error)
}

/// [`renewed`], with what to do about a failure kept beside what to say about it.
async fn renewed_typed(
    account: &Configured,
    credential: Credential,
    secrets: &mail_auth::Vault,
    registry: &ClientRegistry,
    now: jiff::Timestamp,
) -> Result<Credential, PassFailure> {
    let AuthPlan::OAuth { issuer, scopes } = &account.plan.auth else {
        return Ok(credential);
    };
    // Checked before the client is built and before anything is sent: a password account and a
    // still-valid token both leave here without touching the network.
    if tokens::is_fresh(&credential, now) {
        return Ok(credential);
    }
    let Some(client) = clients::client(registry, issuer) else {
        // The account was added with a client id that this installation no longer has, so the
        // token cannot be renewed and saying "authentication failed" would point at the wrong
        // thing entirely.
        //
        // The remedy is the user signing in again, so it is classified as one.
        return Err(PassFailure::reauth(PassError::NoClientId {
            issuer: issuer.clone(),
        }));
    };
    tokens::renew(account.id.clone(), client, scopes, credential, secrets, now)
        .await
        .map_err(|e| PassFailure::of("cannot renew the sign-in: ", e))
}

/// The credential stored for `account`'s sign-in: what the keyring holds for it.
pub(crate) async fn stored_credential(
    account: &Configured,
    secrets: &mail_auth::Vault,
) -> Result<Credential, PassFailure> {
    secrets
        .get(&mail_auth::Entry::new(
            &account.id,
            mail_auth::Slot::IncomingPassword,
        ))
        .await
        // A credential that is not there is one to be asked for again; a keyring that did not
        // answer is waited for, and says so.
        .map_err(|error| match mail_auth::SecretTrouble::of_vault(&error) {
            mail_auth::SecretTrouble::Absent => PassFailure::reauth(PassError::NoCredential {
                auth: account.plan.auth.clone(),
            }),
            trouble @ mail_auth::SecretTrouble::Unreachable(why) => PassFailure {
                retry: trouble.retry(),
                pause: crate::fetch::Pause::Keyring,
                refused: None,
                error: Arc::new(PassError::KeyringUnreachable { why }),
            },
        })
}

/// What keeps an OAuth account's tokens fresh for as long as its engine runs.
///
/// `None` for a password account and for one this installation has no client id for: the first
/// has nothing to renew, and [`renewed`] has already said what is wrong with the second.
///
/// `clock` is where it reads the time. A watch reads the wall clock, because it outlives any
/// `now` it could be handed; a single pass uses the instant it was given, like everything else
/// in it.
fn renewal_for(
    account: &Configured,
    held: &Held,
    secrets: mail_auth::Vault,
    registry: &ClientRegistry,
    clock: Now,
) -> Option<Arc<dyn TokenSource>> {
    let AuthPlan::OAuth { issuer, .. } = &account.plan.auth else {
        return None;
    };
    let client = clients::client(registry, issuer)?.clone();
    let source = OAuthTokens::new(
        account.id.clone(),
        &account.plan,
        client,
        secrets,
        held.clone(),
    )
    .with_clock(clock);
    Some(Arc::new(source))
}

/// The clock a renewal reads in `mode`. See [`renewal_for`].
fn clock_for(mode: Mode, now: jiff::Timestamp) -> Now {
    match mode {
        Mode::Once => Arc::new(move || now),
        Mode::Watch => Arc::new(jiff::Timestamp::now),
    }
}

async fn one(run: &Run<'_>, mode: Mode, hooks: &Hooks) -> Result<Done, PassFailure> {
    let Run {
        store,
        registry,
        now,
        account,
        ..
    } = *run;
    let secrets = run.secrets.clone();
    let cancel = hooks.cancel.get(&account.id).cloned();
    let emitting = |progress| {
        if let Some(sink) = &hooks.progress {
            sink(account.id.clone(), progress);
        }
    };
    let emit: Emit<'_> = Some(&emitting);
    say(emit, Progress::Connecting);
    // Not fatal to the pass: an account that cannot send can still receive. And a token for
    // sending alone is sending's (`crate::runtime::sending`): what it could not have is said on
    // the outbox, when there is something to send, and never asks this account to sign in or
    // wait. The one an account reading through Graph receives with is this pass's to report.
    let sending = sending_token(account, &secrets, registry, now)
        .await
        .err()
        .filter(|_| !crate::runtime::sending::sending_alone(&account.plan));

    let folders = folders_of(store, &account.id)
        .await
        .map_err(|e| PassFailure::of("", e))?;
    let access = access(&account.plan.incoming);
    let mailboxes = to_sync(account, &folders);
    // Nothing cancels a one-shot CLI sync, but the loop requires a token. The window hands in
    // the real one, which is what lets the same engine serve it unchanged.
    let cancel = cancel.unwrap_or_default();

    let report = access
        .pass(
            run,
            Pass {
                mode,
                look: hooks.look,
                mailboxes,
                cancel: &cancel,
                emit,
            },
        )
        .await;
    report.map(|mut done| {
        if let Some(failure) = sending {
            done.trouble(None, failure.retry, failure.error.to_string());
        }
        done
    })
}

/// Tell the sink, if there is one, where the pass has got to.
fn say(emit: Emit<'_>, progress: Progress) {
    if let Some(sink) = emit {
        sink(progress);
    }
}

/// For an account that sends or reads through Graph, a Graph token valid for this pass.
///
/// Its own token beside the IMAP one: Microsoft issues each access token for one resource. An
/// account that reads through Graph has no IMAP one, and reads with this.
async fn sending_token(
    account: &Configured,
    secrets: &mail_auth::Vault,
    registry: &ClientRegistry,
    now: jiff::Timestamp,
) -> Result<(), PassFailure> {
    let AuthPlan::OAuth { issuer, .. } = &account.plan.auth else {
        return Ok(());
    };
    if account.plan.outgoing != Outgoing::Graph && account.plan.incoming != Incoming::Graph {
        return Ok(());
    }
    let client = clients::client(registry, issuer)
        .ok_or_else(|| PassFailure::fatal(PassError::NoClientIdToSend))?;
    let reach = GraphReach::of(&account.plan);
    tokens::graph_token(account.id.clone(), client, reach, secrets, now)
        .await
        .map(|_| ())
        .map_err(|e| PassFailure::of("cannot sign in to Microsoft Graph for sending: ", e))
}

/// Sign in to `address`'s incoming server once, as a pass would, and then to the server it sends
/// through, and say what they answered. Nothing is sent. A sending server that cannot be reached
/// is not an answer: many networks close its port, and the account receives all the same.
///
/// Adding an account only files its password, so a wrong user name or password was first met
/// at the first sync, and arrived as "sign in again" with nothing to say what the server had
/// refused. This is run when the account is added, while the person still has the form in front
/// of them. It reads POP3's `USER`/`PASS`, IMAP's `LOGIN` and a JMAP session fetched with the
/// password or token, and nothing else: an account that signs in in a browser has just done so.
///
/// What it learns of the server (its capabilities and folders) is kept, as a first sync would.
pub async fn check_sign_in(
    store: &Arc<Store>,
    accounts: &Accounts,
    address: &str,
    secrets: mail_auth::Vault,
    now: jiff::Timestamp,
) -> Result<(), CoreError> {
    let address = address.to_lowercase();
    let account = accounts
        .by_address(&address)
        .and_then(Configured::of)
        .ok_or_else(|| {
            CoreError::from(AccountError::Unknown {
                address: address.clone(),
                known: Vec::new(),
            })
        })?;
    if account.plan.incoming.served_from().is_none()
        || !matches!(account.plan.auth, AuthPlan::Password { .. })
    {
        return Ok(());
    }
    // Only a password is tried, so no client id is asked for.
    let registry = ClientRegistry::default();
    let run = Run {
        store,
        secrets: secrets.clone(),
        registry: &registry,
        now,
        account: &account,
        wanted: Default::default(),
    };
    access(&account.plan.incoming).check_sign_in(&run).await?;
    check_sending(&account, secrets).await
}

/// How long the sending server has to answer a sign-in check before it counts as unreachable.
const SENDING_CHECK: std::time::Duration = std::time::Duration::from_secs(30);

/// [`check_sign_in`]'s half for the server `account` sends through, where that is SMTP.
async fn check_sending(account: &Configured, secrets: mail_auth::Vault) -> Result<(), CoreError> {
    let Outgoing::Smtp(server) = &account.plan.outgoing else {
        return Ok(());
    };
    let tokens = Arc::new(tokens::Stored::new(
        account.id.clone(),
        &account.plan,
        secrets,
    ));
    let asked = async {
        Smtp::new(&account.plan, tokens, Clock::system())?
            .check_sign_in(&account.address, &CancellationToken::new())
            .await
    };
    match tokio::time::timeout(SENDING_CHECK, asked).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(mail_backends::Error::Proto(mail_proto::ProtoError::AuthRejected(said)))) => {
            Err(CoreError::from(SyncError::SendingRefused {
                host: server.host.clone(),
                login: account.plan.username(),
                said,
            }))
        }
        Ok(Err(why)) => {
            log::warn!("the server for sending could not be asked about the sign-in: {why}");
            Ok(())
        }
        Err(_) => {
            log::warn!("the server for sending did not answer in time to check the sign-in");
            Ok(())
        }
    }
}

/// The incoming server's name and port when its connections are to be upgraded with STARTTLS
/// (STLS for POP3) before anything is signed in; `None` for implicit TLS or no server.
fn starttls_for(plan: &AccountPlan) -> Option<(String, u16)> {
    plan.incoming
        .server()
        .filter(|server| server.tls == Tls::StartTlsRequired)
        .map(|server| (server.host.clone(), server.port))
}

/// An engine for an IMAP account, signed in with whatever `held` holds when it connects.
fn imap_engine(
    store: &Arc<Store>,
    account: &Configured,
    held: Held,
    secrets: mail_auth::Vault,
) -> ImapEngine {
    // Password *and* bearer token. Only Gmail needs OAuth; every other IMAP server this client
    // will meet authenticates with `LOGIN`, and refusing one meant the IMAP path could not be
    // used at all without registering an OAuth client.
    let mechanism = match held.current() {
        Credential::OAuth { .. } => ImapCommand::AuthenticateXoauth2,
        // A password, and a credential IMAP has no mechanism for (a bearer token, JMAP's; an API
        // key; a kind this build does not know): `LOGIN` is named, and the session refuses the
        // credential before anything is sent (`credential_forbidden`).
        _ => ImapCommand::Login,
    };
    let (username, sasl) = (username_for(&account.plan), sasl_for(&account.plan));
    let starttls = starttls_for(&account.plan);
    let backend = ImapBackend::new(
        account.id.clone(),
        account.caps.clone(),
        // The factory owns authentication, so the backend never names a mechanism and never
        // holds the credential that would decide one. It reads the credential per session, not
        // once: a renewal replaces it in `held`, and a copy taken here would be the token the
        // process started with, for as long as it runs.
        Box::new(move |authenticate, commands: Vec<ImapCommand>| {
            let mut all = Vec::new();
            if authenticate == Authenticate::First {
                all.push(mechanism.clone());
            }
            all.extend(commands);
            let auth = ImapAuth {
                username: username.clone(),
                credential: held.current().session()?,
                sasl: sasl.clone(),
            };
            // A session resumed on a connection already open drops this
            // (`ImapSession::resuming`): that connection was upgraded when it was opened.
            let session = ImapSession::new(auth, all)?;
            Ok(match &starttls {
                Some((host, port)) => session.with_starttls(host.clone(), *port),
                None => session,
            })
        }),
    );
    ImapEngine::new(
        account.id.clone(),
        account.plan.clone(),
        backend,
        store.clone(),
        secrets,
    )
}

/// How long the caller's `now` is good for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// `mailo sync`, and each pass of the scheduler: one pass, so `now` is the whole of it.
    Once,
    /// A connection held for as long as the process lives ([`live`]): it outlives any `now` it
    /// could be handed, so it reads the wall clock.
    Watch,
}

/// Drive one account through a single pass.
///
/// How the pass ended is the return. Passes over time are the scheduler's
/// (`crate::schedule`), which `mailo watch` and the window share; what a watch says
/// between them is [`watcher::told`].
pub async fn drive<E: Driven>(
    engine: &mut E,
    account: &Configured,
    mailboxes: &[MailboxRef],
    cancel: &CancellationToken,
    now: jiff::Timestamp,
) -> PassEnd {
    let result = pass(engine, mailboxes, account, cancel, now, None).await;
    ended(account, result, None)
}

/// How long a live watch sleeps between waits on a server that cannot be waited on, and the
/// floor under one that can ([`live`]).
fn poll_floor(watch: &WatchMode) -> std::time::Duration {
    match watch {
        WatchMode::Poll { every } => *every,
        // An IDLE account still needs a floor: `watch` returns as soon as the server says
        // anything, and a mailbox that is busy would otherwise pass in a tight loop.
        WatchMode::Idle => std::time::Duration::from_secs(30),
    }
}

/// One whole sync pass, whatever the protocol underneath.
///
/// Shared rather than written once per protocol ([`Driven`]), so they cannot drift: each fetches
/// headers, then bodies, then drain the outbox. The surest way to make two paths the same is for
/// there to be one.
///
/// The pass's connection is closed as it ends, however it ends ([`Driven::let_go`]): the
/// next pass is minutes away, and the connection would only sit open until then.
async fn pass<E: Driven>(
    engine: &mut E,
    mailboxes: &[MailboxRef],
    account: &Configured,
    cancel: &CancellationToken,
    now: jiff::Timestamp,
    emit: Emit<'_>,
) -> Result<Done, PassFailure> {
    let passed = pass_on(engine, mailboxes, account, cancel, now, emit).await;
    engine.let_go().await;
    passed
}

/// [`pass`], on whatever connection it is given.
async fn pass_on<E: Driven>(
    engine: &mut E,
    mailboxes: &[MailboxRef],
    account: &Configured,
    cancel: &CancellationToken,
    now: jiff::Timestamp,
    emit: Emit<'_>,
) -> Result<Done, PassFailure> {
    // Reachability first, so an unreachable server reports once rather than three times as each
    // pass opens its own connection.
    say(emit, Progress::Connecting);
    if let Err(e) = engine.reachable().await {
        return unopened(engine, account, now, "", e).await;
    }

    // Ask what the server supports before deciding how to talk to it. Stored capabilities start
    // as the preset's expectation, and an expectation that is never checked is a guess the
    // client acts on for ever — CONDSTORE, MOVE and the special-use folder roles were all
    // undiscoverable until this call existed.
    if engine.caps_are_stale(now).await
        && let Err(e) = engine.refresh_caps(cancel, now).await
    {
        // A refusal that is not the sign-in's is still fatal to the pass: a server that refuses
        // CAPABILITY still delivers mail, but the stored expectation is all there would be to
        // talk to it by.
        return unopened(engine, account, now, "could not read capabilities: ", e).await;
    }

    // The inbox first and in full, then the other folders: a first sync of a large Archive must
    // not be what stands between the user and their new mail. `to_sync` puts them in that order
    // and a failure in a later one does not lose what the earlier ones fetched.
    //
    // Every folder has its own budget, so a pass is bounded by the number of folders times
    // it, and the inbox's share is spent before any folder's: however large a folder's first
    // sync, each pass brings the inbox up to date before it moves on.
    let mut done = Done::default();
    for mailbox in mailboxes {
        hold(engine.store(), &done).await;
        one_mailbox(engine, mailbox, account.keep, cancel, now, &mut done, emit).await?;
        // A refused sign-in ends the fetching, and so does a server that asks to be left alone
        // for a while: every other folder would be one more failed login.
        if report::needs_person(&done.trouble) || report::hold(&done.trouble).is_some() {
            break;
        }
    }

    // The junk filter and the rules, over what arrived in any folder this pass, before the drain
    // so that what they queue leaves in the same pass. After the bodies, so a rule about words in
    // the body finds them for every message the pass had room to fetch.
    if let Some(caps) = engine.caps() {
        arrival(engine.store(), account, caps, now, &mut done).await;
    }

    // And the outbox waits for the person, after what had arrived was acted on.
    if report::needs_person(&done.trouble) {
        done.counts.still_queued =
            crate::runtime::courier::still_queued(engine.store(), &account.id, now).await;
        return Ok(done);
    }

    // The forwards a rule left waiting for attachments, before the drain so that they leave in
    // this pass. Before it too because a queued move would change where the message is.
    if report::hold(&done.trouble).is_none() {
        held_forwards(engine, &account.id, cancel, now).await;
    }

    // Drafts before the outbox: what other devices did is known before anything is put up, so a
    // copy whose upload lost its answer is found rather than put up twice. Its failure stops
    // nothing that was waiting to be sent.
    if report::hold(&done.trouble).is_none()
        && let Err(e) = engine.drafts(cancel, now).await
    {
        done.trouble(None, e.retry(), format!("drafts: {e}"));
    }

    say(emit, Progress::Sending);
    match engine.drain(cancel, now).await {
        Ok(drained) => {
            done.counts.outbox_settled += drained.outbox_settled;
            done.counts.submitted += drained.submitted;
            done.counts.appended += drained.appended;
            done.counts.still_queued = drained.still_queued;
            // The drain classified its own failures, so a credential the outbox found rejected
            // stops the poll loop the way one found by a fetch does.
            done.flags(&drained);
            done.notes(None, drained.needs_attention);
        }
        // Nothing is lost with this pass, so it fails, or was stopped, as at any other step.
        Err(e) if done.counts.arrived.is_empty() => return Err(PassFailure::of("", e)),
        // What arrived was judged and is no longer marked: only this pass can announce it.
        Err(e) => {
            if !matches!(e, RuntimeError::Cancelled) {
                done.trouble(None, e.retry(), e.to_string());
            }
            done.counts.still_queued =
                crate::runtime::courier::still_queued(engine.store(), &account.id, now).await;
        }
    }

    // The folder list, on an account that has never had one: otherwise it arrives with the
    // daily capability refresh, and an account added this morning could not list, rename or
    // delete a folder until tomorrow. After the drain, so it shows any folder work just sent.
    //
    // Not after a refused sign-in or a rate limit, which would only add one more failed login
    // or one more request the server asked not to receive.
    if !cancel.is_cancelled()
        && engine.folders_unlisted().await
        && !report::needs_person(&done.trouble)
        && report::hold(&done.trouble).is_none()
    {
        say(emit, Progress::Folders);
        if let Err(e) = engine.refresh_folders(cancel, now).await {
            done.trouble(None, e.retry(), format!("folders: {e}"));
        }
    }
    Ok(done)
}

/// How a pass ends when its server could not be opened. A refused sign-in is the pass's trouble,
/// so the watch stops and says so: as a plain failure it would be retried every minute, against
/// a credential already refused. Anything else is the pass's failure to run, `prefix` before it.
async fn unopened<E: Driven>(
    engine: &E,
    account: &Configured,
    now: jiff::Timestamp,
    prefix: &'static str,
    e: RuntimeError,
) -> Result<Done, PassFailure> {
    if !e.retry().needs_person() {
        return Err(PassFailure::of(prefix, e));
    }
    let mut done = Done::default();
    done.trouble(None, e.retry(), e.to_string());
    done.counts.still_queued =
        crate::runtime::courier::still_queued(engine.store(), &account.id, now).await;
    Ok(done)
}

/// What `e` says, naming the folder it happened in where the engine has folders.
fn said(folder: Option<&str>, e: &RuntimeError) -> String {
    match folder {
        Some(path) => format!("{path}: {e}"),
        None => e.to_string(),
    }
}

/// Act on what a pass brought, as the person's settings say: the junk filter, their rules and the
/// conversations they muted, then what the rules asked of the client (forwards, replies, a
/// notification). One step for every protocol, between the last fetch and the outbox drain.
///
/// What it acts on is what this pass stored and what one that ended early left behind
/// ([`mail_store::unjudged`]), and that is what is then announced. A failure of it says so and
/// the pass goes on: what it stored is announced all the same, and stays marked to be judged.
async fn arrival(
    store: &Store,
    account: &Configured,
    caps: &mail_domain::AccountCaps,
    now: jiff::Timestamp,
    done: &mut Done,
) {
    let has_server = account.plan.incoming.caps().has_server;
    let own = std::mem::take(&mut done.counts.arrived);
    let ran = async {
        let mut write = store.write().await?;
        let taken = mail_store::unjudged::take(&mut write, &account.id, &own, now).await?;
        let arrived: Vec<MessageId> = taken.iter().map(|one| one.message).collect();
        let ran = crate::arrival::arrive(
            &mut write,
            &account.id,
            has_server,
            caps,
            &arrived,
            account.junk,
            now,
        )
        .await?;
        write.commit().await?;
        let untold = taken.iter().filter(|one| !one.told);
        Ok::<_, StoreError>((untold.map(|one| one.message).collect(), ran))
    }
    .await;
    match ran {
        Ok((arrived, ran)) => {
            done.counts.arrived = arrived;
            done.counts.ruled.extend(ran.acted);
            // Forwards and replies are queued before the drain, so they leave in this pass.
            let noted = crate::rules::speak::carry_out(
                store,
                &ran.effects,
                mail_logic::rules::guard::Occasion::Arrival,
                now,
            )
            .await;
            done.counts.noted.extend(noted);
        }
        Err(e) => {
            done.trouble(
                None,
                mail_domain::Retry::Now,
                format!("rules and the junk filter: {e}"),
            );
            let told = async {
                let mut write = store.write().await?;
                mail_store::unjudged::told(&mut write, &own).await?;
                write.commit().await
            };
            told.await
                .or_log("new mail may be announced again once it is judged");
            done.counts.arrived = own;
        }
    }
}

/// Fetch what the forwards `account` holds are waiting for, and make each whose attachments are
/// all here. One the server will not give a part of is given up, and kept as not done; any other
/// failure leaves it waiting for the next pass.
async fn held_forwards<E: Driven>(
    engine: &mut E,
    account: &AccountId,
    cancel: &CancellationToken,
    now: jiff::Timestamp,
) {
    for held in crate::rules::speak::waiting(engine.store(), account).await {
        let missing = match held.message {
            Some(message) => crate::rules::speak::missing_parts(engine.store(), message)
                .await
                // Read again when it is made, which says why it cannot be.
                .or_log_default("a held forward's message could not be read")
                .into_iter()
                .map(|section| (message, section))
                .collect(),
            None => Vec::new(),
        };
        let mut all_here = true;
        for (message, section) in missing {
            match engine.part(message, &section, cancel).await {
                Ok(()) => {}
                Err(RuntimeError::Cancelled) => return,
                Err(e) if e.retry() == Retry::Fatal => {
                    crate::rules::speak::give_up(engine.store(), &held, &e.to_string(), now).await;
                    all_here = false;
                    break;
                }
                Err(e) => {
                    Err::<(), _>(e).or_log("a forward waits for an attachment");
                    all_here = false;
                    break;
                }
            }
        }
        if all_here {
            crate::rules::speak::forward_held(engine.store(), &held, now).await;
        }
    }
}

/// Most headers one mailbox takes in one pass. The rest wait for the next pass, behind the
/// inbox's.
const HEADERS_PER_PASS: usize = 200;

/// Most bodies one mailbox takes in one pass.
const BODIES_PER_PASS: usize = 100;

/// Most of what a sync left on the server one mailbox fetches in one pass, for an account kept
/// offline in full: twenty attachments or 64 MiB, whichever comes first, and always at least
/// one. A pass is what stands between the user and their next new mail, so a mailbox of large
/// attachments is brought here over many passes rather than in one that does not end.
const PARTS_PER_PASS: PartBudget = PartBudget {
    parts: 20,
    bytes: 64 * 1024 * 1024,
};

/// One mailbox's share of a pass: headers, then the server's view of what is held, then bodies.
///
/// Failures are folded into `report` rather than returned: a folder the server will not select
/// is worth seeing and is not a reason to abandon the mail already in hand. The one returned is
/// a refusal of the protocol itself ([`report::ProtocolRefused`]), which is the account's and not
/// the folder's: every other folder would meet it too, and the pass ends on it so the account
/// says so once.
async fn one_mailbox<E: Driven>(
    engine: &mut E,
    mailbox: &MailboxRef,
    keep: mail_logic::offline::Keep,
    cancel: &CancellationToken,
    now: jiff::Timestamp,
    done: &mut Done,
    emit: Emit<'_>,
) -> Result<(), PassFailure> {
    let path = mailbox.path.as_str();
    let folder = engine.folder(mailbox);
    let headers = |done: u32| Progress::Headers {
        mailbox: path.to_owned(),
        done,
        of: None,
    };
    say(emit, headers(0));
    let mut one = SyncReport::default();
    let ended = engine
        .headers(mailbox, cancel, now, HEADERS_PER_PASS, &mut one)
        .await;
    done.counts.headers_fetched += one.headers_fetched;
    done.counts.arrived.extend(one.arrived);
    hold(engine.store(), done).await;
    done.notes(folder, one.needs_attention);
    say(emit, headers(done_count(one.headers_fetched)));
    // Named, because "cannot select" on a folder the server listed is worth seeing and is not a
    // reason to abandon the mail already in hand.
    if let Err(e) = ended {
        // Classified while the error is still typed. By the time it reaches the user it is
        // prose, and prose is not something a loop can safely decide on.
        let (retry, why) = (e.retry(), said(folder, &e));
        let failure = PassFailure::of("", e);
        if failure.refused.is_some() {
            return Err(failure);
        }
        done.trouble(folder, retry, why);
        return Ok(());
    }

    // What the server knows and a header fetch does not carry: flags, Gmail's labels, and
    // messages that have gone. Without [`Driven::sweep`], mail read on a phone would stay
    // bold, unread counts would be the size of the mailbox, and labels would never arrive,
    // since they ride the same survey.
    //
    // After the header fetch, because a sweep is about messages already held, and before the
    // bodies, so the list is right as soon as it is populated. Failures are reported and do
    // not abandon the mail already in hand, like every other step here.
    say(
        emit,
        Progress::Flags {
            mailbox: path.to_owned(),
        },
    );
    match engine.sweep(mailbox, cancel, now).await {
        Ok(swept) => done.notes(folder, swept.needs_attention),
        Err(e) => done.trouble(folder, e.retry(), said(folder, &e)),
    }

    // Headers first, then bodies smallest-band-first behind them, so the inbox is usable
    // long before the hundred large attachments finish.
    say(emit, Progress::Bodies { done: 0, of: None });
    let mut bodies = SyncReport::default();
    let ended = engine
        .bodies(mailbox, cancel, now, BODIES_PER_PASS, &mut bodies)
        .await;
    done.counts.bodies_fetched += bodies.bodies_fetched;
    done.notes(folder, bodies.needs_attention);
    if let Err(e) = ended {
        done.trouble(folder, e.retry(), said(folder, &e));
        return Ok(());
    }
    say(
        emit,
        Progress::Bodies {
            done: done_count(bodies.bodies_fetched),
            of: None,
        },
    );
    hold(engine.store(), done).await;
    // Then, for an account kept offline in full, what the bodies left on the server, largest
    // last. Only once this pass had room to spare for bodies: while a first sync still has
    // messages to fetch, reading them comes before their attachments.
    if keep == mail_logic::offline::Keep::Everything && bodies.bodies_fetched < BODIES_PER_PASS {
        remote_parts(engine, mailbox, cancel, done).await;
    }
    Ok(())
}

/// Says that this pass is still at work on the new mail it stored, so that another leaves it alone.
/// Said between the steps of a pass, by the clock and not by when the pass began: a large mailbox
/// takes long.
async fn hold(store: &Store, done: &Done) {
    if done.counts.arrived.is_empty() {
        return;
    }
    let held = async {
        let mut write = store.write().await?;
        mail_store::unjudged::hold(&mut write, &done.counts.arrived, jiff::Timestamp::now())
            .await?;
        write.commit().await
    };
    held.await
        .or_log("another pass may act on this one's new mail before its bodies are here");
}

/// A count of messages, as the `u32` a [`Progress`] carries.
fn done_count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Fetch a pass's share of the attachments earlier passes left on the server in `mailbox`.
async fn remote_parts<E: Driven>(
    engine: &mut E,
    mailbox: &MailboxRef,
    cancel: &CancellationToken,
    done: &mut Done,
) {
    let folder = engine.folder(mailbox);
    match engine.parts(mailbox, cancel, PARTS_PER_PASS).await {
        Ok(parts) => {
            done.counts.parts_fetched += parts.parts_fetched;
            done.flags(&parts);
            done.notes(folder, parts.needs_attention);
        }
        Err(e) => done.trouble(folder, e.retry(), said(folder, &e)),
    }
}

/// Fetch `path` on `engine`, which is signed in and reachable: the part of
/// [`SyncOps::folder_now`](crate::SyncOps) every protocol that can fetch one folder shares.
async fn fetch_folder<E: Driven>(
    engine: &mut E,
    run: &Run<'_>,
    path: &str,
) -> Result<Done, PassFailure> {
    let mailbox = MailboxRef {
        account: run.account.id.clone(),
        path: path.to_owned(),
    };
    let cancel = CancellationToken::new();
    let mut done = Done::default();
    one_mailbox(
        engine,
        &mailbox,
        run.account.keep,
        &cancel,
        run.now,
        &mut done,
        None,
    )
    .await?;
    if let Some(caps) = engine.caps() {
        arrival(engine.store(), run.account, caps, run.now, &mut done).await;
    }
    Ok(done)
}

/// The mailboxes the next pass would fetch, per account, by address.
///
/// Reported by `mailo account list`, because "why is my Sent folder empty" is a question a user
/// asks and the answer is a fact this client knows: only these folders are fetched. Exposed
/// rather than duplicated so a test can ask the code rather than restate its rules.
pub async fn mailboxes_by_account(
    reads: &mut impl Reads,
    accounts: &Accounts,
) -> Result<Vec<(String, Vec<String>)>, CoreError> {
    let mut mailboxes = Vec::new();
    for account in connected(accounts) {
        let folders = folders_in(reads, &account.id).await?;
        let paths = to_sync(&account, &folders)
            .into_iter()
            .map(|m| m.path)
            .collect();
        mailboxes.push((account.address, paths));
    }
    Ok(mailboxes)
}

/// The folders the server lists for `account`.
pub(crate) async fn folders_of(
    store: &Store,
    account: &AccountId,
) -> Result<Vec<Folder>, StoreError> {
    let mut read = store.read().await?;
    folders_in(&mut read, account).await
}

/// [`folders_of`], on a snapshot already open.
async fn folders_in(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<Folder>, StoreError> {
    Ok(mail_store::folder::list(reads, account)
        .await?
        .into_iter()
        .map(|stored| stored.folder)
        .collect())
}

/// Which mailboxes a pass should fetch, in the order it should fetch them: the protocol's say
/// (`Access::mailboxes`).
fn to_sync(account: &Configured, folders: &[Folder]) -> Vec<MailboxRef> {
    access(&account.plan.incoming).mailboxes(account, folders)
}

/// Which mailboxes most protocols fetch, in the order they should be fetched: IMAP, POP3 and Graph.
///
/// The inbox first and always, then `Sent` where the server named one.
///
/// Only the inbox was ever fetched, which nothing said and nothing tested: a user who sends mail
/// from their phone opened Sent and found only what this client had sent, and mail archived
/// elsewhere vanished from the inbox without appearing in Archive. `Spam` is deliberately not
/// here — downloading the spam folder to populate a place nobody opens costs a first sync twice
/// over — and neither is `Drafts`, whose server copies are other clients' half-written mail and
/// would collide with this one's outbox.
///
/// POP3 has one mailbox by construction, and a server that answered no roles gets the inbox
/// alone, which is what happened before this existed.
///
/// Then, on an IMAP account whose folders are folders, every other folder the user follows
/// (see [`followed`]), in the order the store lists them. Not on one whose folders are labels:
/// there a folder is a label on mail already fetched from the inbox and Sent, and fetching it
/// again as a mailbox would fetch the account's mail once per label.
fn inbox_and_sent(account: &Configured, folders: &[Folder]) -> Vec<MailboxRef> {
    let mut out = vec![MailboxRef {
        account: account.id.clone(),
        path: "INBOX".to_owned(),
    }];
    // `Sent` and not `Archive`, which is not safe yet. On Gmail the same message is in INBOX
    // *and* in All Mail, and `Message.mailbox` is one role: a pass over All Mail would mark a
    // message that is in the inbox as archived and it would leave the list. That needs the
    // message to carry a set of mailboxes rather than one, which is a domain change and not a
    // sync one. A message in Sent is not also in the inbox, so Sent is safe today.
    if let Some(path) = account.caps.folders.path(MailboxRole::Sent)
        && !path.eq_ignore_ascii_case("INBOX")
    {
        out.push(MailboxRef {
            account: account.id.clone(),
            path: path.to_owned(),
        });
    }
    let folders_are_folders =
        account.plan.incoming.caps().folder_tree && account.caps.labels != ServerLabels::Supported;
    if folders_are_folders {
        for folder in folders
            .iter()
            .filter(|f| followed(f, &account.caps.folders))
        {
            if !out.iter().any(|m| m.path == folder.path) {
                out.push(MailboxRef {
                    account: account.id.clone(),
                    path: folder.path.clone(),
                });
            }
        }
    }
    out
}

/// The mailboxes besides the inbox a push would hear of: the ones a pass fetches that mail
/// arrives in, so not Sent, which only this client fills.
fn pushed_folders(account: &Configured, folders: &[Folder]) -> Vec<MailboxRef> {
    let sent = account.caps.folders.path(MailboxRole::Sent);
    to_sync(account, folders)
        .into_iter()
        .skip(1)
        .filter(|m| sent != Some(m.path.as_str()))
        .take(PUSHED_FOLDERS)
        .collect()
}

/// At most this many folders beside the inbox are named to a server's `NOTIFY`: a server that
/// lists hundreds would be sent a command it may refuse for its length.
const PUSHED_FOLDERS: usize = 50;

/// Whether a pass fetches this folder, beside the inbox and Sent.
///
/// One the user follows (`LSUB`) that can hold mail. An unfollowed one is fetched when it is
/// opened, by [`SyncOps::folder_now`](crate::SyncOps), and not on every pass: a server can list hundreds of them.
///
/// Trash, Junk and Archive are fetched like any folder, and what arrives from them is filed
/// under their roles (`FolderRoles::filed_as`). Not these:
///
/// - Drafts. Its server copies are this client's own uploaded drafts and other clients'
///   half-written mail; fetched as messages they would stand beside the drafts this client
///   already holds, and collide with its outbox.
/// - `\All`, `\Flagged` and `\Important`. They are views of mail held in other folders, and
///   fetching one fetches that mail a second time.
fn followed(folder: &Folder, roles: &FolderRoles) -> bool {
    folder.subscription == Subscription::Subscribed
        && folder.holds == Holds::Mail
        && !folder.path.eq_ignore_ascii_case("INBOX")
        && !matches!(
            folder.special,
            Some(
                SpecialUse::Drafts | SpecialUse::All | SpecialUse::Flagged | SpecialUse::Important
            )
        )
        && roles.role(&folder.path) != Some(MailboxRole::Drafts)
}

// Both live on `AccountPlan` now, because `ImapEngine` needs the same answers to
// authenticate a submission and two derivations of "what do I log in as" is how one of them
// keeps working while the other quietly cannot. The wrappers stay so the tests below keep
// naming what they are testing.
fn username_for(plan: &AccountPlan) -> String {
    plan.username()
}

fn sasl_for(plan: &AccountPlan) -> Vec<SaslMech> {
    plan.sasl()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(minutes: i64) -> jiff::Timestamp {
        crate::support_tests::now() + jiff::SignedDuration::from_mins(minutes)
    }

    async fn finished_end() -> PassEnd {
        PassEnd::Finished(Done::default().of(&configured_account().await))
    }

    fn failed_end(why: &'static str) -> PassEnd {
        PassEnd::Failed {
            account: crate::support_tests::account(),
            address: "ada@example.test".to_owned(),
            retry: Retry::Now,
            error: Arc::new(PassError::KeyringUnreachable { why }),
            pause: crate::fetch::Pause::Unreachable,
            offer: None,
        }
    }

    async fn configured_account() -> Configured {
        let (_dir, store) = mail_store::testing::open().await;
        mail_store::testing::add(&store, &crate::support_tests::account(), "ada@example.test")
            .await;
        connected(
            &crate::gather::accounts(&store, &Default::default())
                .await
                .unwrap(),
        )
        .remove(0)
    }

    #[tokio::test]
    async fn the_same_outcome_within_a_minute_is_not_kept_again() {
        let finished = account::Passes {
            finished: Some(seen(0)),
            failed: None,
        };
        let end = finished_end().await;
        assert!(!worth_keeping(
            &finished,
            &end,
            seen(0) + jiff::SignedDuration::from_secs(59)
        ));
        assert!(worth_keeping(&finished, &end, seen(1)));
        let failed = account::Passes {
            finished: None,
            failed: Some(account::PassFailed {
                at: seen(0),
                why: "down".to_owned(),
            }),
        };
        assert!(!worth_keeping(
            &failed,
            &failed_end("down"),
            seen(0) + jiff::SignedDuration::from_secs(59)
        ));
        assert!(worth_keeping(&failed, &failed_end("down"), seen(1)));
    }

    #[tokio::test]
    async fn a_different_outcome_is_kept_at_once() {
        let finished = account::Passes {
            finished: Some(seen(0)),
            failed: None,
        };
        assert!(worth_keeping(&finished, &failed_end("down"), seen(0)));
        let failed = account::Passes {
            finished: Some(seen(0)),
            failed: Some(account::PassFailed {
                at: seen(0),
                why: "down".to_owned(),
            }),
        };
        let end = finished_end().await;
        assert!(worth_keeping(&failed, &end, seen(0)));
        assert!(worth_keeping(&failed, &failed_end("refused"), seen(0)));
        assert!(worth_keeping(&account::Passes::default(), &end, seen(0)));
    }

    #[tokio::test]
    async fn a_pass_ended_the_same_way_writes_the_record_once() {
        let (_dir, store) = mail_store::testing::open().await;
        let id = crate::support_tests::account();
        mail_store::testing::add(&store, &id, "ada@example.test").await;
        let end = PassEnd::Finished(
            Done::default().of(&connected(
                &crate::gather::accounts(&store, &Default::default())
                    .await
                    .unwrap(),
            )
            .remove(0)),
        );
        let before = *store.generation().borrow();
        remember(&store, &end, seen(0)).await;
        remember(&store, &end, seen(0) + jiff::SignedDuration::from_secs(20)).await;
        remember(&store, &end, seen(0) + jiff::SignedDuration::from_secs(40)).await;
        let after = *store.generation().borrow();
        assert_eq!(after.0 - before.0, 1);
        let mut read = store.read().await.unwrap();
        let kept = account::passes(&mut read, &id).await.unwrap().unwrap();
        assert_eq!(kept.finished, Some(seen(0)));
    }

    #[test]
    fn a_password_login_resolves_to_the_local_part_where_the_preset_says_so() {
        // Getting this wrong is an authentication failure with no explanation.
        let preset = mail_domain::presets::manual_pop3(
            "s1234567@example.edu",
            &mail_domain::presets::ManualPop3 {
                pop3: mail_domain::Endpoint {
                    host: "pop.example.edu".to_owned(),
                    port: 995,
                    tls: mail_domain::Tls::Implicit,
                },
                smtp: mail_domain::Endpoint {
                    host: "smtp.example.edu".to_owned(),
                    port: 465,
                    tls: mail_domain::Tls::Implicit,
                },
                login: Some("s1234567".to_owned()),
            },
        );
        assert_eq!(username_for(&preset.plan), "s1234567");
    }
}
