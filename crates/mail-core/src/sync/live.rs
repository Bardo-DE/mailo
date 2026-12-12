//! Waiting for the server to say something, as data.
//!
//! The scheduler (`crate::engine::schedule`) runs the passes, and wants only the waiting from
//! here: one connection kept open (and, for an IMAP server with no `NOTIFY`, a few more for the
//! folders besides the inbox), and a typed [`Heard`] each time the server, the outbox or the
//! interval has something to say. [`SyncOps::listen`](crate::SyncOps) is that, built from the
//! engine calls a pass makes (`AccountEngine::wait`, `JmapEngine::wait`) and the floor under
//! them ([`super::poll_floor`]), so the window and `mailo watch` cannot disagree about how a
//! server is waited on.
//!
//! It runs no pass and holds no lock on the store: [`crate::engine::AccountEngine::wait`] looks
//! at the outbox with one short query every few seconds and otherwise only sleeps on a socket.
//!
//! # What can be waited on
//!
//! | Incoming | Waits when                                  |
//! |----------|---------------------------------------------|
//! | IMAP     | the stored capabilities say `IDLE`          |
//! | JMAP     | the session names an event source           |
//! | POP3     | never: no server push exists                |
//! | Graph    | a push relay is set ([`super::graph_push`]) |
//! | Local    | never: nothing to fetch                     |
//!
//! A Graph account with no relay is polled, as it always was; with one, it is waited on through
//! the relay's WebSocket (`crate::runtime::graph::push`) at the floor of its poll interval, so the
//! relay only brings new mail sooner, and a relay that cannot be reached leaves it polling.
//!
//! And only an account checked automatically ([`mail_logic::offline::Every::Automatic`]): one the
//! person set to an interval is polled at it, and one set to manually holds no connection at all.

use super::access::{Access, Wait, access};
use super::report::PassFailure;
use super::run::Run;
use super::{Configured, connected_one};
use crate::error::Logged;
use crate::net::time::Clock;
use crate::runtime::graph::push::subscriptions;
use crate::runtime::{RuntimeError, Woke};
use crate::secrets::ClientRegistry;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Accounts;
use mail_store::Store;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How long the connection must have stayed up before it is called established.
///
/// A server that accepts the connection and drops it again would otherwise read as "live" for a
/// moment, once per attempt.
pub const GRACE: Duration = Duration::from_secs(2);

/// The longest a wake that was acted on is waited for before listening again.
///
/// See [`Hold`]. A caller that never answers must not stop the watch for ever.
pub const ACT_CEILING: Duration = Duration::from_secs(10 * 60);

/// The most connections of their own a watch opens to hear of folders besides the inbox, for a
/// server with no `NOTIFY`. Fixed and small: every one is a connection the server counts
/// against the account ([`ConnectionBudget`]).
pub const EXTRA_IDLE: usize = 2;

/// How many folders besides the inbox this account may be watched on connections of their own.
///
/// What the server's budget leaves after the two a client always needs — one to watch, one to
/// work — and never more than [`EXTRA_IDLE`]. A server that allows no more than that watches
/// the inbox alone and the rest wait for the interval.
pub fn extra_idle(caps: &AccountCaps) -> usize {
    usize::from(caps.connections.max)
        .saturating_sub(2)
        .min(EXTRA_IDLE)
}

pub use crate::engine::schedule::Heard;
use mail_logic::schedule::Lost;

impl From<PassFailure> for Lost {
    fn from(failure: PassFailure) -> Self {
        Lost {
            retry: failure.retry,
            why: failure.error.to_string(),
        }
    }
}

/// Why waiting on the server failed, as the scheduler hears it.
pub(super) fn lost(e: &RuntimeError) -> Lost {
    Lost {
        retry: e.retry(),
        why: e.to_string(),
    }
}

/// Why this account cannot be waited on at all.
pub(super) fn unsupported(why: &str) -> Lost {
    Lost {
        retry: Retry::Fatal,
        why: why.to_owned(),
    }
}

pub use crate::engine::schedule::Hold;

/// Whether the account's stored plan and capabilities can be waited on, and the person left it to
/// be: see the table above.
///
/// A Graph account is not here: whether it is pushed to is a setting the store holds, which
/// [`pushing`] reads ([`super::graph_push::relayed`]).
pub fn pushes(account: &Configured) -> bool {
    account.plan.incoming.caps().pushes
        && matches!(account.caps.watch, WatchMode::Idle)
        && account.every == mail_logic::offline::Every::Automatic
}

/// Whether `account` is pushed to through a Graph relay, as the store has it.
async fn relayed(
    store: &Store,
    account: &super::Configured,
) -> Result<bool, mail_store::StoreError> {
    let mut read = store.read().await?;
    Ok(super::graph_push::relayed(&mut read, account).await)
}

/// Every account that can be waited on, as `accounts` describe them: the ones that push, and the
/// Graph accounts the person set a relay for, that are not paused.
pub async fn pushing(store: &Store, accounts: &Accounts) -> Vec<AccountId> {
    futures_util::future::join_all(accounts.syncing().filter_map(super::Configured::of).map(
        async |account| {
            let relayed = account.every == mail_logic::offline::Every::Automatic
                && relayed(store, &account)
                    .await
                    .or_log_default("whether Graph is pushed to could not be read");
            (pushes(&account) || relayed).then_some(account.id)
        },
    ))
    .await
    .into_iter()
    .flatten()
    .collect()
}

impl crate::mail::SyncOps<'_> {
    /// Wait on one account until `cancel` fires or the connection is lost, saying what is heard.
    ///
    /// `Ok(())` means `cancel` fired. `hold` is described at [`Hold`].
    pub async fn listen(
        &self,
        account: AccountId,
        cancel: CancellationToken,
        hold: Option<Hold>,
        grace: Duration,
        heard: &(dyn Fn(Heard) + Sync),
    ) -> Result<(), Lost> {
        let mail = self.0;
        let registry = mail.clients().map_err(|e| unsupported(&e.to_string()))?;
        let accounts = mail
            .roster()
            .await
            .map_err(|e| unsupported(&e.to_string()))?;
        listen_with(
            mail.store().clone(),
            mail.vault(),
            &registry,
            &accounts,
            account,
            Watch {
                cancel,
                hold,
                grace,
                clock: mail.clock().clone(),
            },
            heard,
        )
        .await
    }
}

/// How long a watch lasts and how it is paced: the signal that ends it, the hold on its
/// reconnects ([`Hold`]), the grace after which a wait that has not failed counts as
/// established, and the clock that tells the time and times every wait.
#[derive(Debug)]
pub struct Watch {
    pub cancel: CancellationToken,
    pub hold: Option<Hold>,
    pub grace: Duration,
    pub clock: Clock,
}

/// [`SyncOps::listen`](crate::SyncOps), with the secret store named, so a test can run it.
pub async fn listen_with(
    store: Arc<Store>,
    secrets: crate::secrets::Vault,
    registry: &ClientRegistry,
    accounts: &Accounts,
    account: AccountId,
    watch: Watch,
    heard: &(dyn Fn(Heard) + Sync),
) -> Result<(), Lost> {
    let account = connected_one(accounts, &account)
        .ok_or_else(|| unsupported("that account is no longer configured"))?;
    listen_at(
        store,
        secrets,
        registry,
        &subscriptions(),
        &account,
        watch,
        heard,
    )
    .await
}

/// [`listen_with`], with Graph's subscriptions at `subscriptions` rather than Microsoft's: a
/// test's own listener.
pub async fn listen_at(
    store: Arc<Store>,
    secrets: crate::secrets::Vault,
    registry: &ClientRegistry,
    subscriptions: &str,
    account: &Configured,
    watch: Watch,
    heard: &(dyn Fn(Heard) + Sync),
) -> Result<(), Lost> {
    let run = Run {
        store: &store,
        secrets,
        registry,
        // The watch's clock, because a watch outlives any `now` it could be handed.
        now: watch.clock.now(),
        account,
        wanted: Default::default(),
    };
    listen_on(
        access(&account.plan.incoming),
        &run,
        subscriptions,
        watch,
        heard,
    )
    .await
}

/// [`listen_at`], on the protocol it is given: wait on `run`'s account the way `access` does,
/// and say what is heard. Split out so a test can wait with something that is not a server.
pub(super) async fn listen_on(
    access: &dyn Access,
    run: &Run<'_>,
    subscriptions: &str,
    Watch {
        cancel,
        hold,
        grace,
        clock,
    }: Watch,
    heard: &(dyn Fn(Heard) + Sync),
) -> Result<(), Lost> {
    let mut waiting = access.wait(run, subscriptions, &clock).await?;
    hearing(&mut *waiting, &cancel, hold, grace, &clock, heard).await
}

/// Wait, say what was heard, and wait again, until cancelled or lost.
async fn hearing(
    waiter: &mut dyn Wait,
    cancel: &CancellationToken,
    mut hold: Option<Hold>,
    grace: Duration,
    clock: &Clock,
    heard: &(dyn Fn(Heard) + Sync),
) -> Result<(), Lost> {
    let mut established = false;
    loop {
        let result = {
            let waited = waiter.wait(cancel);
            tokio::pin!(waited);
            if established {
                waited.await
            } else {
                tokio::select! {
                    result = &mut waited => result,
                    () = clock.sleep(grace) => {
                        established = true;
                        heard(Heard::Established);
                        waited.await
                    }
                }
            }
        };
        match result {
            Ok(woke) => {
                let said = said(woke);
                heard(said);
                if said == Heard::Mail {
                    rest(hold.as_mut(), cancel, clock).await;
                }
            }
            Err(RuntimeError::Cancelled) => return Ok(()),
            Err(e) => return Err(lost(&e)),
        }
    }
}

/// What a wake is told as.
pub fn said(woke: Woke) -> Heard {
    Heard::from(woke)
}

/// After a wake for mail: wait until the caller has reacted, the ceiling, or cancellation.
async fn rest(hold: Option<&mut Hold>, cancel: &CancellationToken, clock: &Clock) {
    let Some(hold) = hold else { return };
    tokio::select! {
        _ = hold.changed() => {}
        () = clock.sleep(ACT_CEILING) => {}
        () = cancel.cancelled() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::access::fake::{Fake, Step};
    use super::*;
    use crate::support_tests::{account, caps};
    use std::sync::Mutex;

    #[test]
    fn a_wake_is_told_as_what_it_was() {
        assert_eq!(said(Woke::Mail), Heard::Mail);
        assert_eq!(said(Woke::Due), Heard::Due);
        assert_eq!(said(Woke::Interval), Heard::Interval);
    }

    /// An account whose protocol is whatever the test hands in, so nothing is connected to.
    async fn configured_account() -> (tempfile::TempDir, Arc<Store>, Configured) {
        let (dir, store) = mail_store::testing::open().await;
        let store = Arc::new(store);
        let plan = AccountPlan {
            address: "ada@example.test".to_owned(),
            incoming: Incoming::Local,
            outgoing: Outgoing::Nowhere,
            auth: AuthPlan::Password {
                username: Username::SameAsAddress,
                sasl: vec![SaslMech::Plain],
            },
            identities: Vec::new(),
        };
        let caps = caps();
        let mut write = store.write().await.unwrap();
        mail_store::account::put(
            &mut write,
            &mail_store::account::NewAccount {
                id: &account(),
                plan: &plan,
                caps: Some(&caps),
                at: caps.observed_at,
            },
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
        let accounts = crate::gather::accounts(&store, &Default::default())
            .await
            .unwrap();
        let one = connected_one(&accounts, &account()).unwrap();
        (dir, store, one)
    }

    /// Listen on `access` for `lasting`, then cancel; returns how it ended and what it heard.
    async fn listening(
        access: &dyn Access,
        grace: Duration,
        lasting: Duration,
    ) -> (Result<(), Lost>, Vec<Heard>) {
        let (_dir, store, account) = configured_account().await;
        let clock = Clock::paused();
        let run = Run {
            store: &store,
            secrets: crate::secrets::Vault::in_memory(),
            registry: &ClientRegistry::default(),
            now: clock.now(),
            account: &account,
            wanted: Default::default(),
        };
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let seen = Mutex::new(Vec::new());
        let heard = |h| seen.lock().unwrap().push(h);
        let hearing = listen_on(
            access,
            &run,
            "",
            Watch {
                cancel,
                hold: None,
                grace,
                clock: clock.clone(),
            },
            &heard,
        );
        let cancelling = async {
            clock.sleep(lasting).await;
            stop.cancel();
        };
        let (ended, ()) = tokio::join!(hearing, cancelling);
        (ended, seen.into_inner().unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_announcing_mail_is_heard_once_the_wait_is_held() {
        let fake = Fake::waiting([Step::After(Duration::from_millis(60), Woke::Mail)]);
        let (ended, heard) =
            listening(&fake, Duration::from_millis(20), Duration::from_millis(300)).await;
        assert_eq!(heard, [Heard::Established, Heard::Mail], "held, then told");
        assert_eq!(ended, Ok(()), "cancelling is not a loss");
    }

    #[tokio::test(start_paused = true)]
    async fn a_quiet_wait_is_held_and_released_on_cancel() {
        let fake = Fake::waiting([]);
        let (ended, heard) =
            listening(&fake, Duration::from_millis(20), Duration::from_millis(200)).await;
        assert_eq!(heard, [Heard::Established], "nothing said");
        assert_eq!(ended, Ok(()));
    }

    /// A protocol that overrides nothing it cannot do is refused before anything is waited on.
    #[tokio::test(start_paused = true)]
    async fn a_protocol_that_cannot_be_waited_on_is_a_loss_that_is_never_established() {
        struct Deaf;
        impl Access for Deaf {
            fn pass<'a>(
                &'a self,
                _: &'a Run<'a>,
                _: super::super::access::Pass<'a>,
            ) -> super::super::access::Answer<'a, super::super::report::Done> {
                Box::pin(std::future::ready(Ok(Default::default())))
            }
        }
        let (ended, heard) =
            listening(&Deaf, Duration::from_millis(20), Duration::from_millis(100)).await;
        let lost = ended.expect_err("nothing to wait on");
        assert!(matches!(lost.retry, Retry::Fatal), "{lost:?}");
        assert!(lost.why.contains("cannot be waited on"), "{}", lost.why);
        assert!(heard.is_empty());
    }
}
