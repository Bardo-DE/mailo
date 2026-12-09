//! Why a protocol exchange failed.
//!
//! One enum for the whole crate: IMAP, POP3, SMTP and JMAP all end in the same question at the
//! outbox, whether trying again can help. This crate answers it with data: [`Refusal`] says
//! whether a refusal was transient or permanent, [`ProtoError::Throttled`] carries the server's
//! own hint. What to do about each (how long to wait, when to give up) is the program's policy,
//! decided where the failure is consumed, not here.

use std::time::Duration;

/// Whether a refusal may succeed if repeated.
///
/// Load-bearing: the consumer retries a `Transient` refusal and gives up on a `Permanent` one,
/// undoing the local change, so getting this wrong either discards the user's mail or retries
/// a hopeless operation forever.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// SMTP 4xx, or an equivalent "try again later". Greylisting lives here.
    Transient,
    /// SMTP 5xx, IMAP `NO` on a malformed request, or anything that will not change on its own.
    Permanent,
}

/// A protocol-level failure.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProtoError {
    /// The server's response did not parse. Never a panic: every byte here is hostile.
    #[error("malformed response: {0}")]
    Malformed(String),
    /// A well-formed refusal: IMAP `NO`, SMTP 4xx/5xx, POP3 `-ERR`.
    ///
    /// The class is a field rather than something encoded in `text`, because the outbox has to
    /// branch on it and string-sniffing a prefix breaks the moment a message is reworded.
    #[error("server refused ({kind:?}): {text}")]
    Refused { kind: Refusal, text: String },
    #[error("authentication rejected: {0}")]
    AuthRejected(String),
    #[error("connection closed unexpectedly")]
    UnexpectedEof,
    /// The server is rate-limiting or over quota: IMAP `[LIMIT]`, `[OVERQUOTA]`, Gmail's
    /// "too many simultaneous connections", SMTP 421.
    ///
    /// A distinct variant because it must **not** be fatal. Gmail caps daily IMAP transfer and
    /// simultaneous connections and answers excess with a lockout measured in hours; treating
    /// that as a permanent refusal would apply the undo patch and discard work that would have
    /// succeeded tomorrow. `retry_after` is the server's hint when it gives one.
    #[error("server is rate-limiting: {reason}")]
    Throttled {
        reason: String,
        retry_after: Option<Duration>,
    },
    /// The server lacks something the operation needs.
    #[error("server does not support {0}")]
    Unsupported(String),
}
