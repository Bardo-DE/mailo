//! What goes wrong on a connection, and the words that carry it.

use mail_domain::{Retry, Retryable};
use std::borrow::Cow;
use std::time::Duration;

/// What a failure carries as its cause, kept as the error it was rather than as its text.
pub type Source = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Something went wrong on the wire: a connection, a handshake, a lookup, a request.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NetError {
    /// A connection or a request to `to` failed in the library that made it (the HTTP client, the
    /// resolver, the socket's WebSocket); `source` is that library's own error, not its text.
    #[error("{to}: {source}")]
    Connect {
        to: Cow<'static, str>,
        #[source]
        source: Source,
    },
    #[error("TLS: {0}")]
    Tls(#[from] TlsError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// The other end went quiet for longer than `doing` may take: no byte, no acknowledgement,
    /// no close. A NAT or a provider that drops a connection without a word leaves exactly
    /// this, a socket that looks open and never speaks again, so waiting on is only a hang.
    #[error("no answer from the server for {}s while {doing}", .after.as_secs())]
    Stalled {
        doing: &'static str,
        after: Duration,
    },
    /// What was asked cannot be done over this transport, or is not a thing to ask.
    #[error("unsupported io: {0}")]
    Unsupported(String),
    /// A URL that is not one, as text was given for it.
    #[error("{text:?} is not a URL: {source}")]
    NotAUrl {
        text: String,
        #[source]
        source: url::ParseError,
    },
    /// A server answered a lookup with a status that is neither the answer nor a refusal that
    /// means something.
    #[error("{at}: the server answered HTTP {status}")]
    Status { at: String, status: u16 },
    /// The peer ended the connection, and `peer` is who it was.
    #[error("{0} closed the connection")]
    Closed(&'static str),
    /// A session was needed and none had been opened.
    #[error("no session is open")]
    NoSession,
}

impl NetError {
    /// A failure of `to` in a library, keeping the library's own error.
    pub fn connect(to: impl Into<Cow<'static, str>>, source: impl Into<Source>) -> Self {
        NetError::Connect {
            to: to.into(),
            source: source.into(),
        }
    }

    /// Whether the other end could not be reached, or stopped answering, as opposed to answering
    /// with something unwanted.
    pub fn is_unreachable(&self) -> bool {
        matches!(
            self,
            NetError::Connect { .. }
                | NetError::Io(_)
                | NetError::Stalled { .. }
                | NetError::Tls(_)
        )
    }
}

/// What went wrong securing a connection.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TlsError {
    /// The handshake with `host` failed: a bad chain, a reset, a protocol it would not speak.
    #[error("{host}: {source}")]
    Handshake {
        host: String,
        #[source]
        source: std::io::Error,
    },
    /// The host is not a name a certificate can be checked against.
    #[error("{host} is not a valid server name")]
    BadServerName { host: String },
    /// A relay's connection is already secured by the relay, so there is nothing to upgrade.
    #[error("a relay's connection is already secured by the relay")]
    Relayed,
    /// Upgrading twice is a bug in the caller.
    #[error("already upgraded")]
    AlreadyUpgraded,
    /// The transport was used while its upgrade was still under way.
    #[error("transport used mid-upgrade")]
    MidUpgrade,
    /// The one TLS configuration could not be built: the platform's verifier is unavailable.
    #[error("the TLS configuration: {0}")]
    Config(#[source] rustls::Error),
    /// A connection to `host:port` was asked for without TLS, and every connection made here signs
    /// in with a password or a token.
    #[error(
        "refusing to sign in to {host}:{port} without TLS: a password or token would cross the network in the clear"
    )]
    Plaintext { host: String, port: u16 },
    /// A URL that would carry a password over a connection that is not secured.
    #[error("{url} is not HTTPS, and the account's password would cross the network in the clear")]
    Cleartext { url: String },
}

impl Retryable for NetError {
    fn retry(&self) -> Retry {
        match self {
            // A dropped connection or a name that did not resolve this second. Reconnecting is
            // the whole remedy, and the cost is one round trip.
            // A connection that went silent is one that is gone, whatever the socket says: the
            // same remedy, a new one.
            NetError::Connect { .. }
            | NetError::Io(_)
            | NetError::Stalled { .. }
            | NetError::Status { .. }
            | NetError::Closed(_)
            | NetError::NoSession => Retry::After(Duration::from_secs(5)),
            // Either the clock is wrong, the network is hostile, or the server really did
            // present a bad chain. None of those is fixed by trying again in a loop, and
            // retrying a rejected certificate is how a client teaches its user to ignore it.
            NetError::Tls(_) => Retry::Fatal,
            NetError::Unsupported(_) | NetError::NotAUrl { .. } => Retry::Fatal,
        }
    }
}

/// `work`, or [`NetError::Stalled`] once `limit` has passed without it finishing.
///
/// The one way a network await in this workspace is bounded, so that running out of time is always
/// the same typed error, which [`Retryable::retry`] answers with a reconnect. Generic over the
/// caller's error so the same bound serves a crate that wraps [`NetError`] in its own.
pub async fn within<T, E: From<NetError>>(
    limit: Duration,
    doing: &'static str,
    work: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, E> {
    tokio::time::timeout(limit, work).await.unwrap_or_else(|_| {
        Err(NetError::Stalled {
            doing,
            after: limit,
        }
        .into())
    })
}
