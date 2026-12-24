//! The relay's side of push and Graph's subscriptions, as single requests and one socket. What is
//! kept between them, and when each is due, is the caller's.
//!
//! Graph sends change notifications only to a public HTTPS webhook, which a desktop client does
//! not have. A relay is that webhook (`relay/` in the repository, a Cloudflare Worker anyone can
//! deploy on an account of their own): Graph posts to it, and it forwards each notification over
//! a WebSocket this side holds open.

use super::client::{GRAPH, accepted, refusal_text, said, segment, unless_gone};
use super::error::{Asked, GraphError};
use crate::backend::Error;
use crate::net::time::Clock;
use crate::net::{NetError, within};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest, http};

/// Graph's subscriptions, for the signed-in user.
pub fn subscriptions() -> String {
    format!("{}/subscriptions", mail_domain::providers::graph().root)
}

/// What is subscribed to: messages arriving in the inbox. Other folders are found by the poll.
pub const RESOURCE: &str = "me/mailFolders('inbox')/messages";

/// How long a subscription is asked for.
///
/// Graph allows a message subscription 10 080 minutes (under seven days) today; 4 230 (under
/// three days) was the limit before, and is what is asked for, so a tenant or a cloud that still
/// holds to the older one does not refuse it. Graph's documentation warns that asking for more
/// than the limit will fail, not be shortened.
pub const LIFETIME: SignedDuration = SignedDuration::from_mins(4230);

/// A subscription with less than this left is renewed. A day leaves a computer that was asleep
/// for most of one room to wake and renew before Graph lets the subscription go.
pub const RENEW_WITHIN: SignedDuration = SignedDuration::from_hours(24);

/// How often the socket is pinged. The relay answers without waking (Cloudflare's hibernation
/// auto-response); a NAT that forgot the connection is found by the silence after.
const PING: Duration = Duration::from_secs(30);

/// How long a ping may go unanswered, with nothing else heard either, before the socket is called
/// lost.
const SILENCE: Duration = Duration::from_secs(90);

/// How a socket is kept: pinged every `ping`, and lost once a ping has gone unanswered for
/// `silence`. [`PING`] and [`SILENCE`], except under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pacing {
    pub ping: Duration,
    pub silence: Duration,
}

impl Default for Pacing {
    fn default() -> Self {
        Pacing {
            ping: PING,
            silence: SILENCE,
        }
    }
}

/// The largest message or frame taken from the relay. Its alerts are a few hundred bytes.
const MAX_FRAME: usize = 64 * 1024;

/// The longest a request to the relay, or the socket's opening, may take.
const OPENING: Duration = Duration::from_secs(30);

/// The ping the relay answers with [`PONG`] without waking.
const PING_TEXT: &str = "ping";
const PONG: &str = "pong";

/// Bytes of randomness in a key and in a listening secret.
const RANDOM_BYTES: usize = 32;

/// When a subscription made at `now` is asked to end.
pub fn expiry(now: Timestamp) -> Timestamp {
    now + LIFETIME
}

/// Whether a subscription ending at `expires` is renewed at `now`: it has less than
/// [`RENEW_WITHIN`] left, or has ended.
pub fn renewal_due(expires: Timestamp, now: Timestamp) -> bool {
    expires.duration_since(now) <= RENEW_WITHIN
}

/// Whether a subscription ending at `expires` has ended at `now`, so is made again rather than
/// renewed.
pub fn lapsed(expires: Timestamp, now: Timestamp) -> bool {
    expires <= now
}

/// A relay's base URL, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relay(url::Url);

/// Why a relay's address was not taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayRefused {
    #[error("that is not a web address")]
    NotAnAddress,
    /// Graph posts only to HTTPS, and the listening secret must not cross the network in the
    /// clear. Plain HTTP is taken on this computer's own loopback, for a relay run locally.
    #[error("the relay's address must start with https://")]
    NotHttps,
    #[error("the relay's address cannot carry a query, a fragment or a password")]
    Extras,
}

impl Relay {
    /// The relay at `text`: `https://` (or `http://` on loopback), a host, and optionally a path
    /// it is mounted under. A trailing `/` is dropped.
    pub fn parse(text: &str) -> Result<Relay, RelayRefused> {
        let url = url::Url::parse(text.trim()).map_err(|_| RelayRefused::NotAnAddress)?;
        let host = url.host_str().ok_or(RelayRefused::NotAnAddress)?;
        match url.scheme() {
            "https" => {}
            "http" if loopback(host) => {}
            _ => return Err(RelayRefused::NotHttps),
        }
        if url.query().is_some()
            || url.fragment().is_some()
            || url.password().is_some()
            || !url.username().is_empty()
        {
            return Err(RelayRefused::Extras);
        }
        let mut url = url;
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&path);
        Ok(Relay(url))
    }

    /// The base, as written: no trailing `/`.
    pub fn as_str(&self) -> &str {
        self.0.as_str().trim_end_matches('/')
    }

    /// `<relay>/graph/<rest>`.
    fn at(&self, rest: &str) -> String {
        format!("{}/graph/{rest}", self.as_str())
    }

    /// Where Graph posts the notifications for `key`, and its lifecycle notifications.
    pub fn notify(&self, key: &str) -> String {
        self.at(&format!("notify/{key}"))
    }

    /// Where this side registers a key.
    pub fn register(&self) -> String {
        self.at("register")
    }

    /// Where this side listens for `key`'s alerts: the same address as a WebSocket's.
    pub fn listen(&self, key: &str) -> String {
        let http = self.at(&format!("listen/{key}"));
        match http.strip_prefix("https://") {
            Some(rest) => format!("wss://{rest}"),
            None => format!("ws://{}", http.trim_start_matches("http://")),
        }
    }

    fn host(&self) -> &str {
        // `parse` refused an address without a host: there is always one.
        // An IPv6 host is written in brackets in an address, and not in a connection.
        self.0
            .host_str()
            // Never empty: `parse` refused an address without a host.
            .unwrap_or_default()
            .trim_start_matches('[')
            .trim_end_matches(']')
    }

    fn port(&self) -> u16 {
        self.0.port_or_known_default().unwrap_or(443)
    }

    fn secure(&self) -> bool {
        self.0.scheme() == "https"
    }
}

fn loopback(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.eq_ignore_ascii_case("localhost")
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `bytes` of randomness, as URL-safe text.
pub fn random() -> String {
    use rand::RngCore as _;
    let mut bytes = [0u8; RANDOM_BYTES];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The SHA-256 of `text`, in lowercase hex: what the relay keeps of a secret.
pub fn digest(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// The `clientState` Graph is given, derived from the listening secret.
///
/// One secret kept rather than two, and a subscription made again later carries the same
/// `clientState` the relay was registered with. The relay holds only the SHA-256 of the secret,
/// and that does not give this (a different input is hashed), so the relay cannot listen with
/// what it learns from Graph's posts, nor post with what it keeps.
pub fn client_state(secret: &str) -> String {
    let derived = Sha256::digest(format!("mailo graph clientState\n{secret}").as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(derived)
}

/// What a frame from the relay says.
///
/// A lifecycle frame names the subscription it is about. One made before, by this listener or an
/// earlier one, can still be heard of after it was let go, and is not the current one's to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Alert {
    /// A message was created in the inbox.
    Mail,
    /// The relay dropped notifications while nobody listened, or Graph says it did (`missed`).
    Missed,
    /// Graph removed this subscription (`subscriptionRemoved`): it is made again.
    Removed(String),
    /// Graph wants this subscription reauthorised (`reauthorizationRequired`): it is renewed.
    Reauthorize(String),
    /// The relay answered a ping.
    Pong,
}

/// What a text frame from the relay is, or `None` for one this side does not know.
///
/// `{"type":"change","subscriptionId":…,"changeType":"created","resource":…}`,
/// `{"type":"lifecycle","subscriptionId":…,"lifecycleEvent":"subscriptionRemoved"}`,
/// `{"type":"missed"}`, or `pong`.
pub fn alert_of(text: &str) -> Option<Alert> {
    if text.trim() == PONG {
        return Some(Alert::Pong);
    }
    // A frame that is not JSON is not an alert, and waking for it would be a pass for nothing.
    let value: Value = serde_json::from_str(text).ok()?;
    match value.get("type")?.as_str()? {
        "change" => Some(Alert::Mail),
        "missed" => Some(Alert::Missed),
        "lifecycle" => {
            let id = || {
                value
                    .get("subscriptionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            match value.get("lifecycleEvent")?.as_str()? {
                "subscriptionRemoved" => Some(Alert::Removed(id()?)),
                "reauthorizationRequired" => Some(Alert::Reauthorize(id()?)),
                "missed" => Some(Alert::Missed),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The relay did not do what it was asked.
fn relay_refused(status: u16, body: &str) -> Error {
    GraphError::RelayRefused {
        status,
        said: body.chars().take(200).collect(),
    }
    .into()
}

fn unreachable(what: &'static str, e: impl Into<crate::net::Source>) -> Error {
    Error::Net(NetError::connect(what, e))
}

/// Register `key` at `relay`, to be listened to with `secret`.
pub async fn register(
    http: &reqwest::Client,
    relay: &Relay,
    key: &str,
    secret: &str,
) -> Result<(), Error> {
    let body = json!({
        "key": key,
        "clientStateHash": digest(&client_state(secret)),
        "listenTokenHash": digest(secret),
    });
    let response = http
        .post(relay.register())
        .json(&body)
        .timeout(OPENING)
        .send()
        .await
        .map_err(|e| unreachable("the push relay", e))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let text = refusal_text(response).await;
    Err(relay_refused(status.as_u16(), &text))
}

/// A subscription Graph holds: what it calls it, and when it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    pub id: String,
    pub expires: Timestamp,
}

/// Ask Graph at `subscriptions` to post `key`'s notifications to `relay`, until [`expiry`].
pub async fn subscribe(
    http: &reqwest::Client,
    subscriptions: &str,
    access: &str,
    relay: &Relay,
    key: &str,
    secret: &str,
    now: Timestamp,
) -> Result<Subscription, Error> {
    let notify = relay.notify(key);
    let body = json!({
        "changeType": "created",
        "notificationUrl": notify,
        "lifecycleNotificationUrl": notify,
        "resource": RESOURCE,
        "expirationDateTime": stamp(expiry(now)),
        "clientState": client_state(secret),
    });
    let post = http.post(subscriptions).json(&body);
    // Nothing there to subscribe at is a subscription not made.
    let answer = graph(post, access, "subscribe").await?.unwrap_or_default();
    let id = answer
        .get("id")
        .and_then(Value::as_str)
        .ok_or(GraphError::SubscriptionUnnamed)?;
    Ok(Subscription {
        id: id.to_owned(),
        expires: ends(&answer).unwrap_or_else(|| expiry(now)),
    })
}

/// How a renewal went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Renewed {
    /// The subscription now ends then.
    Until(Timestamp),
    /// Graph no longer has it: it is made again.
    Gone,
}

/// Renew subscription `id` at `subscriptions`, to [`expiry`] from `now`. A `PATCH` also answers
/// Graph's `reauthorizationRequired`.
pub async fn renew(
    http: &reqwest::Client,
    subscriptions: &str,
    access: &str,
    id: &str,
    now: Timestamp,
) -> Result<Renewed, Error> {
    let wanted = expiry(now);
    let url = format!("{subscriptions}/{}", segment(id));
    let body = json!({ "expirationDateTime": stamp(wanted) });
    let patch = http.patch(url).json(&body);
    Ok(
        match graph(patch, access, "renew the subscription").await? {
            Some(answer) => Renewed::Until(ends(&answer).unwrap_or(wanted)),
            None => Renewed::Gone,
        },
    )
}

/// Delete subscription `id` at `subscriptions`. One already gone is deleted.
pub async fn unsubscribe(
    http: &reqwest::Client,
    subscriptions: &str,
    access: &str,
    id: &str,
) -> Result<(), Error> {
    let url = format!("{subscriptions}/{}", segment(id));
    graph(http.delete(url), access, "remove the subscription")
        .await
        .map(drop)
}

/// One authenticated request to Graph's subscriptions: its JSON, or `None` for `404`, a
/// subscription that is not there.
async fn graph(
    request: reqwest::RequestBuilder,
    access: &str,
    doing: &'static str,
) -> Result<Option<Value>, Error> {
    let response = request
        .bearer_auth(access)
        .send()
        .await
        .map_err(|e| unreachable(GRAPH, e))?;
    Ok(
        match unless_gone(accepted(Asked::Subscription { doing }, response).await)? {
            Some(answer) => Some(said(answer).await),
            None => None,
        },
    )
}

/// An instant as Graph writes one.
fn stamp(at: Timestamp) -> String {
    format!("{:.0}", at)
}

/// When Graph says a subscription ends.
fn ends(answer: &Value) -> Option<Timestamp> {
    let text = answer.get("expirationDateTime")?.as_str()?;
    text.parse::<Timestamp>()
        // An instant written some other way is the one asked for: the caller falls back to it.
        .ok()
}

/// A byte stream a socket is held over: plain on loopback, TLS everywhere else.
trait Io: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> Io for T {}

/// The WebSocket to the relay.
pub struct Socket {
    ws: WebSocketStream<Box<dyn Io>>,
    /// When it opened, for its holder to let go of it in time.
    pub opened: Timestamp,
    /// When the next ping is due. Kept here rather than timed from each call, since a wait ends
    /// at every poll interval, which may be shorter than [`PING`].
    ping: Timestamp,
    /// When the ping still waiting for an answer was sent. Any frame answers it: what matters is
    /// that the relay is still there.
    unanswered: Option<Timestamp>,
    pacing: Pacing,
    clock: Clock,
}

/// What opening the socket found.
pub enum Opened {
    Socket(Box<Socket>),
    /// The relay does not know the key, or not with this secret: it was redeployed, or its
    /// storage cleared. Registered again.
    Unknown,
}

fn lost() -> Error {
    Error::Net(NetError::Closed("the push relay"))
}

/// Open the socket to `relay` for `key`, presenting `secret`, to be kept at `pacing`.
pub async fn open_socket(
    relay: &Relay,
    key: &str,
    secret: &str,
    pacing: Pacing,
    clock: Clock,
) -> Result<Opened, Error> {
    within(OPENING, "opening the push relay's connection", async {
        let tcp = tokio::net::TcpStream::connect((relay.host(), relay.port()))
            .await
            .map_err(|e| unreachable("the push relay", e))?;
        let io: Box<dyn Io> = if relay.secure() {
            Box::new(crate::net::transport::Transport::wrap(tcp, relay.host()).await?)
        } else {
            Box::new(tcp)
        };
        let mut request = relay
            .listen(key)
            .into_client_request()
            .map_err(|e| unreachable("the push relay's address", e))?;
        let bearer = http::HeaderValue::from_str(&format!("Bearer {secret}"))
            .map_err(|e| unreachable("the push relay's secret", e))?;
        request
            .headers_mut()
            .insert(http::header::AUTHORIZATION, bearer);
        let config = tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME));
        match tokio_tungstenite::client_async_with_config(request, io, Some(config)).await {
            Ok((ws, _)) => {
                let now = clock.now();
                Ok(Opened::Socket(Box::new(Socket {
                    ws,
                    opened: now,
                    ping: now + pacing.ping,
                    unanswered: None,
                    pacing,
                    clock,
                })))
            }
            Err(tungstenite::Error::Http(response))
                if matches!(response.status().as_u16(), 401 | 403 | 404 | 410) =>
            {
                Ok(Opened::Unknown)
            }
            Err(e) => Err(unreachable("the push relay", e)),
        }
    })
    .await
}

impl Socket {
    /// The next alert, pinging the relay while it is quiet. An error when the socket closes, or a
    /// ping has gone unanswered, with nothing else heard either, for the pacing's `silence`.
    ///
    /// Nothing reads the socket while a pass runs between two waits, so the frames that came
    /// meanwhile are read first (`biased`) and only then the clock: a pass longer than the silence
    /// is not the relay going quiet.
    pub async fn next(&mut self) -> Result<Alert, Error> {
        loop {
            let deadline = match self.unanswered {
                Some(sent) => sent + self.pacing.silence,
                None => self.ping,
            };
            tokio::select! {
                biased;
                frame = self.ws.next() => {
                    let frame = match frame {
                        None => return Err(lost()),
                        Some(Err(e)) => return Err(unreachable("the push relay", e)),
                        Some(Ok(frame)) => frame,
                    };
                    self.unanswered = None;
                    match frame {
                        Message::Text(text) => match alert_of(text.as_str()) {
                            Some(Alert::Pong) | None => {}
                            Some(alert) => return Ok(alert),
                        },
                        Message::Close(_) => return Err(lost()),
                        Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {}
                    }
                }
                () = self.clock.sleep_until(deadline) => {
                    if self.unanswered.is_some() {
                        return Err(Error::Net(NetError::Stalled {
                            doing: "listening to the push relay",
                            after: self.pacing.silence,
                        }));
                    }
                    let now = self.clock.now();
                    self.ping = now + self.pacing.ping;
                    self.unanswered = Some(now);
                    self.ws
                        .send(Message::text(PING_TEXT))
                        .await
                        .map_err(|e| unreachable("the push relay", e))?;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{Retry, Retryable};

    fn at(minutes: i64) -> Timestamp {
        Timestamp::from_second(1_700_000_000).unwrap() + SignedDuration::from_mins(minutes)
    }

    #[test]
    fn a_subscription_is_asked_for_within_graph_s_limit_for_messages() {
        // 10 080 minutes today, 4 230 before: what is asked for is under both.
        assert!(LIFETIME <= SignedDuration::from_mins(4230));
        assert_eq!(expiry(at(0)), at(4230));
        assert!(RENEW_WITHIN < LIFETIME);
    }

    #[test]
    fn a_subscription_is_renewed_a_day_before_it_ends_and_made_again_once_it_has() {
        let expires = at(4230);
        assert!(!renewal_due(expires, at(0)));
        assert!(!renewal_due(expires, at(4230 - 24 * 60 - 1)));
        assert!(renewal_due(expires, at(4230 - 24 * 60)));
        assert!(!lapsed(expires, at(4229)));
        assert!(lapsed(expires, at(4230)));
        assert!(renewal_due(expires, at(5000)));
    }

    #[test]
    fn a_relay_is_https_or_this_computer() {
        let relay = Relay::parse(" https://relay.example.test/mailo/ ").unwrap();
        assert_eq!(relay.as_str(), "https://relay.example.test/mailo");
        assert_eq!(
            relay.notify("k1"),
            "https://relay.example.test/mailo/graph/notify/k1"
        );
        assert_eq!(
            relay.listen("k1"),
            "wss://relay.example.test/mailo/graph/listen/k1"
        );
        assert_eq!(
            relay.register(),
            "https://relay.example.test/mailo/graph/register"
        );
        let local = Relay::parse("http://127.0.0.1:8787").unwrap();
        assert_eq!(local.listen("k"), "ws://127.0.0.1:8787/graph/listen/k");
        assert_eq!(
            Relay::parse("http://relay.example.test"),
            Err(RelayRefused::NotHttps)
        );
        assert_eq!(
            Relay::parse("https://relay.example.test/?a=b"),
            Err(RelayRefused::Extras)
        );
        assert_eq!(
            Relay::parse("relay.example.test"),
            Err(RelayRefused::NotAnAddress)
        );
        assert_eq!(
            Relay::parse("ftp://relay.example.test"),
            Err(RelayRefused::NotHttps)
        );
    }

    #[test]
    fn the_relay_keeps_hashes_that_give_neither_secret() {
        let secret = "s3cret";
        let state = client_state(secret);
        assert_eq!(
            state,
            client_state(secret),
            "the same secret, the same state"
        );
        assert_ne!(state, client_state("other"));
        assert!(state.len() <= 128, "Graph takes at most 128 characters");
        assert_ne!(digest(secret), digest(&state));
        assert_eq!(digest("abc").len(), 64);
        assert_ne!(random(), random());
    }

    #[test]
    fn a_frame_says_what_happened_and_nothing_unknown_wakes() {
        assert_eq!(
            alert_of(
                r#"{"type":"change","subscriptionId":"s","changeType":"created","resource":"r"}"#
            ),
            Some(Alert::Mail)
        );
        assert_eq!(alert_of(r#"{"type":"missed"}"#), Some(Alert::Missed));
        assert_eq!(
            alert_of(
                r#"{"type":"lifecycle","subscriptionId":"s1","lifecycleEvent":"subscriptionRemoved"}"#
            ),
            Some(Alert::Removed("s1".to_owned()))
        );
        assert_eq!(
            alert_of(
                r#"{"type":"lifecycle","subscriptionId":"s2","lifecycleEvent":"reauthorizationRequired"}"#
            ),
            Some(Alert::Reauthorize("s2".to_owned()))
        );
        // One that names no subscription is about none this side holds.
        assert_eq!(
            alert_of(r#"{"type":"lifecycle","lifecycleEvent":"subscriptionRemoved"}"#),
            None
        );
        assert_eq!(
            alert_of(r#"{"type":"lifecycle","lifecycleEvent":"missed"}"#),
            Some(Alert::Missed)
        );
        assert_eq!(alert_of("pong"), Some(Alert::Pong));
        assert_eq!(alert_of(r#"{"type":"other"}"#), None);
        assert_eq!(alert_of("not json"), None);
    }

    /// A relay on loopback that upgrades whatever asks, answers `ping` with `pong` while
    /// `answers` is true, and sends down the socket what it is given.
    async fn relay_on_loopback(
        answers: bool,
    ) -> (Relay, tokio::sync::mpsc::UnboundedSender<&'static str>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = Relay::parse(&format!(
            "http://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            loop {
                tokio::select! {
                    frame = said.recv() => match frame {
                        Some(frame) => ws.send(Message::text(frame)).await.unwrap(),
                        None => return,
                    },
                    heard = ws.next() => match heard {
                        Some(Ok(Message::Text(text))) if answers && text.as_str() == PING_TEXT => {
                            ws.send(Message::text(PONG)).await.unwrap();
                        }
                        Some(Ok(_)) => {}
                        _ => return,
                    },
                }
            }
        });
        (relay, say)
    }

    const QUICK: Pacing = Pacing {
        ping: Duration::from_millis(40),
        silence: Duration::from_millis(150),
    };

    async fn socket_to(relay: &Relay) -> Box<Socket> {
        match open_socket(relay, "k", "s", QUICK, Clock::system())
            .await
            .unwrap()
        {
            Opened::Socket(socket) => socket,
            Opened::Unknown => panic!("the loopback relay knows every key"),
        }
    }

    const CHANGE: &str = r#"{"type":"change","subscriptionId":"s","changeType":"created"}"#;

    #[tokio::test]
    async fn a_pass_longer_than_the_silence_is_not_the_relay_going_quiet() {
        let (relay, say) = relay_on_loopback(true).await;
        let mut socket = socket_to(&relay).await;
        say.send(CHANGE).unwrap();
        assert_eq!(socket.next().await.unwrap(), Alert::Mail);
        // A pass runs, and nobody reads the socket for longer than the silence. The relay is
        // there all the while: the next wait hears the next alert rather than calling it lost.
        tokio::time::sleep(QUICK.silence * 3).await;
        say.send(CHANGE).unwrap();
        assert_eq!(socket.next().await.unwrap(), Alert::Mail);
        // And it keeps pinging, answered, past the silence, until an alert.
        let later = say.clone();
        tokio::spawn(async move {
            tokio::time::sleep(QUICK.silence * 3).await;
            later.send(CHANGE).unwrap();
        });
        assert_eq!(socket.next().await.unwrap(), Alert::Mail);
    }

    #[tokio::test]
    async fn a_ping_unanswered_for_the_silence_is_a_lost_socket() {
        let (relay, _say) = relay_on_loopback(false).await;
        let mut socket = socket_to(&relay).await;
        let clock = Clock::system();
        let started = clock.now();
        let error = socket.next().await.unwrap_err();
        assert!(
            matches!(error, Error::Net(NetError::Stalled { after, .. }) if after == QUICK.silence),
            "{error:?}"
        );
        assert!(
            clock.now().duration_since(started)
                >= SignedDuration::try_from(QUICK.ping + QUICK.silence).unwrap()
        );
    }

    #[test]
    fn graph_s_refusals_wait_rather_than_spin() {
        let refused = |status, after| {
            GraphError::refused(
                Asked::Subscription { doing: "subscribe" },
                status,
                "",
                after,
            )
        };
        assert_eq!(refused(401, None).retry(), Retry::NeedsReauth);
        assert!(matches!(
            refused(403, None).retry(),
            Retry::After(d) if d >= Duration::from_secs(3600)
        ));
        assert_eq!(
            refused(429, Some(Duration::from_secs(9))).retry(),
            Retry::After(Duration::from_secs(9))
        );
    }
}
