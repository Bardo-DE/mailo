//! Push for an account that reads through Microsoft Graph, by way of a relay.
//!
//! Graph sends change notifications only to a public HTTPS webhook, which a desktop client does
//! not have. A relay is that webhook (`relay/` in the repository, a Cloudflare Worker anyone can
//! deploy on an account of their own): Graph posts to it, and it forwards each notification over
//! a WebSocket this side holds open. The relay is told no more than it needs to route a ping:
//!
//! 1. **Register.** A random key names this account's notifications at the relay, and a random
//!    listening secret is what this side presents to hear them. `POST /graph/register` carries
//!    the key and the SHA-256 of the secret and of the subscription's `clientState`, never either
//!    one; the secret is kept in the keyring as an account secret ([`crate::secrets::Slot::ApiKey`]), and
//!    the `clientState` is derived from it ([`crate::backend::graph::relay::client_state`]), so there is one secret to keep.
//! 2. **Subscribe.** `POST /subscriptions` asks Graph for `created` notifications on the inbox's
//!    messages, sent to `<relay>/graph/notify/<key>` with the `clientState`, and its lifecycle
//!    notifications to the same address. Graph's token goes to Graph and nowhere else.
//! 3. **Listen.** `GET <relay>/graph/listen/<key>` upgrades to a WebSocket with the secret as a
//!    bearer. Each frame is an alert with ids in it and no mail: [`Alert`].
//! 4. **Renew.** A subscription lasts [`crate::backend::graph::relay::LIFETIME`] and is renewed with a `PATCH` once it has less
//!    than [`crate::backend::graph::relay::RENEW_WITHIN`] left; one Graph or the relay says is gone is made again.
//!
//! A wait ([`Listener::wait`]) is the IMAP one's shape: an alert is [`Woke::Mail`], a send coming
//! due is [`Woke::Due`], the account's own poll interval is [`Woke::Interval`] (so nothing a poll
//! would have found is found later than without a relay; the relay only brings new mail sooner),
//! and a socket held for [`IDLE_REARM`] is let go and opened afresh at the next wait. A socket
//! that closes or goes silent is an error, and the scheduler reconnects with its backoff while the
//! account polls as before.

/// What a relay is registered with, for whoever plays one.
pub use crate::backend::graph::relay::{client_state, digest};

use crate::backend::graph::GraphError;
use crate::backend::graph::relay::{
    Alert, Opened, Pacing, Relay, Renewed, Socket, Subscription, lapsed, open_socket, random,
    register, renew, renewal_due, subscribe, unsubscribe,
};
use crate::net::time::Clock;
use crate::runtime::error::Logged;
use crate::runtime::pass::due_alarm;
use crate::runtime::{IDLE_REARM, RuntimeError, Woke};
use crate::secrets::OAuthClient;
use crate::secrets::tokens::{self, GraphReach};
use crate::secrets::{Credential, SecretText};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::AccountPlan;
use mail_store::account::{GraphPush, Registered, Subscribed};
use mail_store::{Store, StoreError};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

/// Where the listening secret is filed: one per account, gone with the account.
pub fn secret_key(account: AccountId) -> crate::secrets::Entry {
    crate::secrets::Entry::new(&account, crate::secrets::Slot::ApiKey)
}

/// What ended one turn of a wait.
enum Step {
    Alert(Result<Alert, crate::backend::Error>),
    Rearm,
    Interval,
    Due,
    Cancel,
}

/// One account's push: what is registered at the relay, the subscription at Graph, and the
/// socket. Built by [`Listener::open`] for each connection a watch holds, and waited on by
/// [`Listener::wait`] as an engine is.
pub struct Listener {
    account: AccountId,
    store: Arc<Store>,
    secrets: crate::secrets::Vault,
    client: OAuthClient,
    reach: GraphReach,
    http: reqwest::Client,
    /// Graph's subscriptions: [`crate::backend::graph::relay::subscriptions`], except under test.
    subscriptions: String,
    relay: Relay,
    key: String,
    secret: Zeroizing<String>,
    subscription: Option<Subscribed>,
    socket: Option<Box<Socket>>,
    /// How often the outbox is looked in while waiting.
    outbox: Duration,
    /// Set up anew since the last wait, so notifications may have been missed: the next wait
    /// says so at once.
    owed: bool,
    /// Registered by this listener: a relay that refuses the key again is refusing, not
    /// forgetting.
    fresh: bool,
    pacing: Pacing,
    clock: Clock,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("account", &self.account)
            .field("relay", &self.relay)
            .field("subscription", &self.subscription)
            .finish_non_exhaustive()
    }
}

/// What the account's relay is, as a failure when it has none to push through.
fn relay_of(held: &GraphPush) -> Result<Relay, RuntimeError> {
    let text = held.relay.as_deref().ok_or(GraphError::NoRelay)?;
    Ok(Relay::parse(text).map_err(|source| GraphError::BadRelay {
        text: text.to_owned(),
        source,
    })?)
}

/// A subscription, as the store keeps one.
fn subscribed(Subscription { id, expires }: Subscription) -> Subscribed {
    Subscribed { id, expires }
}

/// What the store holds of `account`'s push.
async fn push_held(store: &Store, account: &AccountId) -> Result<GraphPush, StoreError> {
    let mut read = store.read().await?;
    mail_store::account::graph_push(&mut read, account).await
}

impl Listener {
    /// Set `account`'s push up as far as it is not already: registered at its relay, subscribed
    /// at `subscriptions` (normally [`crate::backend::graph::relay::subscriptions`]), and the subscription not near its end.
    /// The socket is opened by the first wait.
    pub async fn open(
        account: AccountId,
        plan: &AccountPlan,
        store: Arc<Store>,
        secrets: crate::secrets::Vault,
        client: OAuthClient,
        subscriptions: &str,
        clock: Clock,
    ) -> Result<Self, RuntimeError> {
        let held = push_held(&store, &account).await?;
        let relay = relay_of(&held)?;
        let mut this = Listener {
            account,
            store,
            secrets,
            client,
            reach: GraphReach::of(plan),
            http: crate::net::http::http_client()?,
            subscriptions: subscriptions.trim_end_matches('/').to_owned(),
            relay,
            key: String::new(),
            secret: Zeroizing::new(String::new()),
            subscription: None,
            socket: None,
            outbox: crate::runtime::pass::OUTBOX_LOOK,
            owed: false,
            fresh: false,
            pacing: Pacing::default(),
            clock,
        };
        let kept = this.kept_secret().await?;
        match (held.registered, kept) {
            (Some(registered), Some(secret)) if registered.relay == this.relay.as_str() => {
                this.key = registered.key;
                this.secret = secret;
                this.subscription = held.subscription;
            }
            (_, _) => {
                // Made for another relay, or its secret is gone: Graph would go on posting to an
                // address nobody listens at until it lapsed.
                if let Some(old) = held.subscription {
                    this.let_go(&old.id).await;
                }
                this.register_again().await?;
            }
        }
        let now = this.clock.now();
        this.keep_subscribed(now, false).await?;
        Ok(this)
    }

    /// The listening secret kept for the account, or `None` when there is none.
    async fn kept_secret(&self) -> Result<Option<Zeroizing<String>>, RuntimeError> {
        match self.secrets.get(&secret_key(self.account.clone())).await {
            Ok(Credential::ApiKey(secret)) => Ok(Some(Zeroizing::new(secret.expose().to_owned()))),
            Ok(_) => Ok(None),
            Err(e) => match crate::secrets::SecretTrouble::of_vault(&e) {
                crate::secrets::SecretTrouble::Absent => Ok(None),
                crate::secrets::SecretTrouble::Unreachable(_) => Err(e.into()),
            },
        }
    }

    /// A Graph access token for the account, renewed if it has to be.
    async fn access(&self) -> Result<Zeroizing<String>, RuntimeError> {
        let credential = tokens::graph_token(
            self.account.clone(),
            &self.client,
            self.reach,
            &self.secrets,
            self.clock.now(),
        )
        .await?;
        match credential {
            Credential::OAuth { access, .. } => Ok(Zeroizing::new(access.expose().to_owned())),
            _ => Err(GraphError::NoSignIn.into()),
        }
    }

    /// Delete subscription `id`, as well as can be done: one that stays lapses on its own.
    async fn let_go(&self, id: &str) {
        let gone = match self.access().await {
            Ok(access) => unsubscribe(&self.http, &self.subscriptions, &access, id)
                .await
                .map_err(RuntimeError::from),
            Err(e) => Err(e),
        };
        gone.or_log("a Graph subscription no longer listened to could not be removed");
    }

    /// Register a new key and secret at the relay, and keep them. The subscription made for the
    /// old key is forgotten with it.
    async fn register_again(&mut self) -> Result<(), RuntimeError> {
        let key = random();
        let secret = Zeroizing::new(random());
        register(&self.http, &self.relay, &key, &secret).await?;
        // The secret first: a key kept without its secret is registered again next time, where
        // a secret without its key is only overwritten.
        self.secrets
            .set(
                &secret_key(self.account.clone()),
                &Credential::ApiKey(SecretText::new(secret.as_str().to_owned())),
            )
            .await?;
        let registered = Registered {
            relay: self.relay.as_str().to_owned(),
            key,
        };
        let mut write = self.store.write().await?;
        mail_store::account::push_registered(&mut write, &self.account, &registered).await?;
        write.commit().await?;
        self.key = registered.key;
        self.secret = secret;
        self.subscription = None;
        self.socket = None;
        self.owed = true;
        self.fresh = true;
        Ok(())
    }

    /// Make sure there is a subscription that is not near its end at `now`: renewed when it is
    /// (or `now` regardless, with `reauthorize`), made again when Graph no longer has it.
    async fn keep_subscribed(
        &mut self,
        now: Timestamp,
        reauthorize: bool,
    ) -> Result<(), RuntimeError> {
        if let Some(held) = &self.subscription {
            if !reauthorize && !renewal_due(held.expires, now) {
                return Ok(());
            }
            if !lapsed(held.expires, now) {
                let access = self.access().await?;
                match renew(&self.http, &self.subscriptions, &access, &held.id, now).await? {
                    Renewed::Until(expires) => {
                        let renewed = Subscribed {
                            id: held.id.clone(),
                            expires,
                        };
                        self.keep_subscription(Some(&renewed)).await?;
                        self.subscription = Some(renewed);
                        return Ok(());
                    }
                    Renewed::Gone => {}
                }
            }
        }
        self.subscribe_again(now).await
    }

    /// Make a new subscription, the one before it (if any) being gone.
    async fn subscribe_again(&mut self, now: Timestamp) -> Result<(), RuntimeError> {
        self.subscription = None;
        self.keep_subscription(None).await?;
        let access = self.access().await?;
        let made = subscribe(
            &self.http,
            &self.subscriptions,
            &access,
            &self.relay,
            &self.key,
            &self.secret,
            now,
        )
        .await?;
        let made = subscribed(made);
        self.keep_subscription(Some(&made)).await?;
        self.subscription = Some(made);
        self.owed = true;
        Ok(())
    }

    /// Keep `subscription` as the account's, or none.
    async fn keep_subscription(&self, subscription: Option<&Subscribed>) -> Result<(), StoreError> {
        let mut write = self.store.write().await?;
        mail_store::account::push_subscribed(&mut write, &self.account, subscription).await?;
        write.commit().await.map(drop)
    }

    /// The subscription as it stands: Graph's id, and when it ends.
    pub fn subscription(&self) -> Option<&Subscribed> {
        self.subscription.as_ref()
    }

    /// Whether `id` is the subscription held now, so a lifecycle frame about it is acted on.
    fn current(&self, id: &str) -> bool {
        self.subscription.as_ref().is_some_and(|held| held.id == id)
    }

    /// Wait for an alert from the relay, a send coming due, or `poll`, whichever is first. See
    /// the module's documentation. Reads the wall clock, as a watch must.
    pub async fn wait(
        &mut self,
        cancel: &CancellationToken,
        poll: Duration,
    ) -> Result<Woke, RuntimeError> {
        // The relay set now. One changed while this listened is listened to afresh, by a listener
        // opened for it: this one's key, subscription and socket are all the old relay's.
        let set = relay_of(&push_held(&self.store, &self.account).await?)?;
        if set != self.relay {
            self.socket = None;
            return Err(GraphError::RelayChanged.into());
        }
        if std::mem::take(&mut self.owed) {
            return Ok(Woke::Mail);
        }
        let started = self.clock.now();
        self.keep_subscribed(started, false).await?;
        let alarm = due_alarm(
            self.clock.clone(),
            self.store.clone(),
            self.account.clone(),
            started,
            self.outbox,
        );
        let clock = self.clock.clone();
        let interval = clock.sleep(poll);
        tokio::pin!(alarm, interval);
        loop {
            if self.socket.is_none() {
                match open_socket(
                    &self.relay,
                    &self.key,
                    &self.secret,
                    self.pacing,
                    self.clock.clone(),
                )
                .await?
                {
                    Opened::Socket(socket) => self.socket = Some(socket),
                    Opened::Unknown if self.fresh => {
                        return Err(GraphError::RelayKeyRefused.into());
                    }
                    Opened::Unknown => {
                        if let Some(old) = self.subscription.take() {
                            self.let_go(&old.id).await;
                        }
                        self.register_again().await?;
                        self.subscribe_again(self.clock.now()).await?;
                        self.owed = false;
                        return Ok(Woke::Mail);
                    }
                }
            }
            let Some(socket) = self.socket.as_mut() else {
                continue;
            };
            let rearm = socket.opened + IDLE_REARM;
            let step = tokio::select! {
                alert = socket.next() => Step::Alert(alert),
                () = self.clock.sleep_until(rearm) => Step::Rearm,
                () = &mut interval => Step::Interval,
                () = &mut alarm => Step::Due,
                () = cancel.cancelled() => Step::Cancel,
            };
            match step {
                Step::Alert(Ok(Alert::Mail | Alert::Missed)) => return Ok(Woke::Mail),
                Step::Alert(Ok(Alert::Removed(id))) if self.current(&id) => {
                    self.subscribe_again(self.clock.now()).await?;
                    self.owed = false;
                    return Ok(Woke::Mail);
                }
                Step::Alert(Ok(Alert::Reauthorize(id))) if self.current(&id) => {
                    self.keep_subscribed(self.clock.now(), true).await?;
                    if std::mem::take(&mut self.owed) {
                        return Ok(Woke::Mail);
                    }
                }
                // About a subscription let go before, or the relay answering a ping.
                Step::Alert(Ok(Alert::Removed(_) | Alert::Reauthorize(_) | Alert::Pong)) => {}
                Step::Alert(Err(e)) => {
                    self.socket = None;
                    return Err(e.into());
                }
                Step::Rearm => {
                    self.socket = None;
                    return Ok(Woke::Interval);
                }
                Step::Interval => return Ok(Woke::Interval),
                Step::Due => return Ok(Woke::Due),
                Step::Cancel => return Err(RuntimeError::Cancelled),
            }
        }
    }
}
