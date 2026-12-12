//! Runtime failures.

use crate::net::NetError;
use crate::secrets::{CredentialError, SecretTrouble, VaultError};
use mail_domain::{Retry, Retryable};
use mail_proto::{ProtoError, Refusal};
use std::time::Duration;

/// Something went wrong outside the protocol machines.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeError {
    /// A failure on the wire: a connection, a handshake, a request, a stall, or a transport that
    /// cannot do what was asked. It is [`NetError`]'s, and answers [`Retryable::retry`] as it does.
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("protocol: {0}")]
    Proto(#[from] mail_proto::ProtoError),
    #[error("store: {0}")]
    Store(#[from] mail_store::StoreError),
    /// An ingest was written in part: what it did write is kept ([`crate::write::ChunkError`]).
    /// Boxed, as it carries the patch of what was written and the error would be large.
    #[error("store: {0}")]
    Ingest(Box<crate::write::ChunkError>),
    #[error("composing: {0}")]
    Compose(#[from] mail_domain::mime::MimeError),
    #[error("cryptography: {0}")]
    Crypto(#[from] email_crypto::Error),
    /// A credential could not be read, kept, renewed or minted. What it asks of the person is
    /// [`SecretTrouble::of`]'s to say.
    #[error(transparent)]
    Credential(CredentialError),
    /// The credential kept for the account is not the kind this needs.
    #[error(transparent)]
    Unusable(#[from] UnusableCredential),
    /// The account keeps its mail on this computer ([`mail_domain::Incoming::Local`]): there is
    /// no server to do this with. The field says what was attempted: "send from", "connect to".
    #[error("this account keeps its mail on this computer; there is no server to {0}")]
    NoServer(&'static str),
    /// The engine was asked to stop.
    #[error("cancelled")]
    Cancelled,
    /// Microsoft Graph refused, or could not be used as asked.
    #[error(transparent)]
    Graph(#[from] crate::runtime::graph::GraphError),
    /// A one-click unsubscribe did not go through. See [`crate::runtime::unsubscribe`].
    #[error("{0}")]
    Unsubscribe(crate::runtime::unsubscribe::UnsubscribeFailure),
    /// A CardDAV exchange did not work. See [`crate::runtime::carddav`].
    #[error("{0}")]
    CardDav(crate::runtime::carddav::CardDavFailure),
    /// An IMAP server's folder list, or Graph's, named no inbox. RFC 3501 gives every account
    /// one, and Graph every mailbox, so the list is not one to keep: stored, it would read as an
    /// account with no folders at all.
    #[error("the server listed no Inbox among its folders")]
    NoInbox,
    /// The server refused a token the issuer had just issued, or one it had refused already
    /// after a renewal. The issuer stands by the sign-in, so signing in again would mint the
    /// same token: the server will not let this account in over this protocol, which is the
    /// mailbox's or the organisation's setting (IMAP or SMTP switched off), not the password —
    /// or the token is another account's than the address it is presented for.
    #[error(
        "the server refused a sign-in the issuer has just renewed, so signing in again would not \
         help: the server may have this protocol switched off for the account, or the sign-in \
         was to a different account than this address ({0})"
    )]
    RefusedFresh(Box<RuntimeError>),
}

/// The credential an account keeps is not what an operation needs. Signing in again replaces it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UnusableCredential {
    /// Graph is the account's route, and nothing Graph can use is stored for it.
    #[error("no Microsoft Graph sign-in is stored for {address}")]
    NoGraphSignIn { address: String },
    /// Sending through Graph needs a token, and the account keeps a password.
    #[error("sending through Graph needs a Microsoft sign-in, not a password")]
    GraphNeedsToken,
    /// An account that reads through Graph signs in with Microsoft, and this one does not.
    #[error("an account that reads through Microsoft Graph signs in with Microsoft")]
    GraphNeedsMicrosoft,
    /// No OAuth client is configured for Microsoft, so there is no way to sign in to Graph.
    #[error("no OAuth client id is configured, so Microsoft Graph cannot be signed in to")]
    NoOAuthClient,
    /// What is kept for Graph is not a token.
    #[error("the Microsoft Graph credential kept for this account is not a token")]
    GraphNotAToken,
    /// What is kept is an API key or a key pair, which is never kept as a sign-in.
    #[error("the credential kept for this account is not a password or token")]
    NotAPasswordOrToken,
    /// The keyring's entry for a key or certificate holds another kind of secret.
    #[error("the keyring entry for {kind} {fingerprint} holds something else")]
    HoldsSomethingElse { kind: KeyKind, fingerprint: String },
}

/// What a keyring entry was meant to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyKind {
    #[error("S/MIME certificate")]
    Smime,
    #[error("OpenPGP key")]
    OpenPgp,
}

/// How a protocol failure is handled: mailo's policy over the facts [`ProtoError`] carries.
pub fn proto_retry(error: &ProtoError) -> Retry {
    match error {
        // A dropped connection is the common case and costs one reconnect.
        ProtoError::UnexpectedEof => Retry::Now,
        // Retrying cannot help; the user has to reauthenticate.
        ProtoError::AuthRejected(_) => Retry::NeedsReauth,
        // 4xx and its equivalents mean "not now". Greylisting is the common case and many
        // servers do it deliberately on first contact, so treating a transient refusal as fatal
        // would apply the undo patch and DISCARD the user's outgoing message.
        ProtoError::Refused {
            kind: Refusal::Transient,
            ..
        } => Retry::After(Duration::from_secs(60)),
        // The message is gone, or the server will refuse this forever. Undo the local change
        // rather than retrying into a loop.
        ProtoError::Refused {
            kind: Refusal::Permanent,
            ..
        }
        | ProtoError::Unsupported(_) => Retry::Fatal,
        // Backing off is the entire remedy, and hammering makes the lockout longer. An hour is
        // the floor when the server offers no hint, because Gmail's own lockouts are measured in
        // hours.
        ProtoError::Throttled { retry_after, .. } => {
            Retry::After(retry_after.unwrap_or(Duration::from_secs(3600)))
        }
        // Possibly our parser, possibly a transient truncation. Back off rather than hammering,
        // and keep the operation so a fix ships without data loss.
        ProtoError::Malformed(_) => Retry::After(Duration::from_secs(60)),
        // A failure this build does not know is not a reason to drop the user's change.
        _ => Retry::After(Duration::from_secs(60)),
    }
}

impl From<crate::write::ChunkError> for RuntimeError {
    fn from(error: crate::write::ChunkError) -> RuntimeError {
        RuntimeError::Ingest(Box::new(error))
    }
}

impl Retryable for RuntimeError {
    fn retry(&self) -> Retry {
        match self {
            // The wire's own answer: reconnect for a dropped or silent connection, never for a
            // rejected certificate.
            RuntimeError::Net(e) => e.retry(),
            // A fact about the message, not about the network. Retrying rebuilds the same
            // bytes and fails the same way, forever.
            RuntimeError::Compose(e) => e.retry(),
            // Every crypto failure is a fact about the bytes or the keys: asking again re-runs it.
            RuntimeError::Crypto(_) => Retry::Fatal,
            // The machines' failures, classified here: the transient/permanent split and rate
            // limiting.
            RuntimeError::Proto(e) => proto_retry(e),
            RuntimeError::Store(e) => e.retry(),
            RuntimeError::Ingest(e) => e.source.retry(),
            // Missing is a sign-in to ask for; a locked keyring is a wait (`SecretTrouble`).
            RuntimeError::Credential(e) => e.retry(),
            RuntimeError::Unusable(_) => Retry::NeedsReauth,
            // Nothing will change: the account has no server and never will.
            RuntimeError::NoServer(_) => Retry::Fatal,
            // Not a failure: the user closed the app or switched accounts.
            RuntimeError::Cancelled => Retry::Fatal,
            RuntimeError::Graph(e) => e.retry(),
            RuntimeError::Unsubscribe(failure) => failure.retry(),
            RuntimeError::CardDav(failure) => failure.retry(),
            // The server's answer, and it will give the same one next time.
            RuntimeError::NoInbox | RuntimeError::RefusedFresh(_) => Retry::Fatal,
        }
    }
}

/// The vault's failure is the runtime's credential failure.
impl From<VaultError> for RuntimeError {
    fn from(error: VaultError) -> Self {
        RuntimeError::Credential(CredentialError::Vault(error))
    }
}

/// A failure over a credential is the runtime's failure of the same kind; one on the wire is the
/// wire's.
impl From<CredentialError> for RuntimeError {
    fn from(error: CredentialError) -> Self {
        match error {
            CredentialError::Net(error) => RuntimeError::Net(error),
            other => RuntimeError::Credential(other),
        }
    }
}

impl RuntimeError {
    /// What this failure, from reading a secret, asks of the person: [`SecretTrouble::of`] for
    /// the failures that are the store's, a sign-in for anything else.
    pub fn secret_trouble(&self) -> SecretTrouble {
        match self {
            RuntimeError::Credential(error) => SecretTrouble::of(error),
            _ => SecretTrouble::Absent,
        }
    }
}

/// A server's refusal of a token the issuer has just issued, said as what it is.
///
/// The rule every engine follows after `TokenSource::after_refusal`: a refusal of the token it
/// minted (`AfterRefusal::TryAgain`, then refused), or of one it minted earlier
/// (`AfterRefusal::StillRefused`), is not [`Retry::NeedsReauth`]. The issuer is the authority
/// on the sign-in and has just renewed it, so asking the user to sign in again sends them
/// round a loop that mints the same token: a Microsoft 365 mailbox with IMAP or SMTP switched
/// off answers every token with `NO AUTHENTICATE failed.`, and read as a refused credential it
/// asked for a sign-in straight after one had succeeded. Anything that is not a refused
/// credential passes through as it was.
pub fn refused_fresh(error: RuntimeError) -> RuntimeError {
    if matches!(error.retry(), Retry::NeedsReauth) {
        RuntimeError::RefusedFresh(Box::new(error))
    } else {
        error
    }
}

/// A JMAP method's refusal is a protocol failure like any other, classified where its type is
/// read (`mail_proto::jmap::MethodError`).
impl From<mail_proto::jmap::MethodError> for RuntimeError {
    fn from(error: mail_proto::jmap::MethodError) -> Self {
        RuntimeError::Proto(error.into())
    }
}

/// A failure dropped on purpose, and not in silence: it goes to the log with what was being done.
///
/// For the places where carrying on is right (a window with an unreadable preference still
/// opens; a list that cannot be read is empty and says so), but where `.ok()` or
/// `unwrap_or_default()` would have left nobody any way to learn why.
pub trait Logged<T> {
    /// The value, or `None` after saying why there is none.
    fn or_log(self, doing: &str) -> Option<T>;

    /// The value, or the default after saying why.
    fn or_log_default(self, doing: &str) -> T
    where
        T: Default;
}

impl<T, E: std::fmt::Display> Logged<T> for Result<T, E> {
    fn or_log(self, doing: &str) -> Option<T> {
        match self {
            Ok(value) => Some(value),
            Err(why) => {
                log::warn!("{doing}: {why}");
                None
            }
        }
    }

    fn or_log_default(self, doing: &str) -> T
    where
        T: Default,
    {
        // the default is the point: `or_log` has already said why there is no value
        self.or_log(doing).unwrap_or_default()
    }
}
