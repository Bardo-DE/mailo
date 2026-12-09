//! Why a header, a link or an input could not be used.
//!
//! Every error is a fact about the input, never the network: asking again re-runs the same
//! failure. Branch on [`Error::kind`]; the text is for people and may change.

use std::fmt;

/// The result of an operation in this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Text was refused.
///
/// Never a panic: every byte reaching this crate came from a stranger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Error {
    kind: ErrorKind,
}

impl Error {
    /// Why it failed.
    #[must_use]
    pub fn kind(&self) -> &ErrorKind {
        &self.kind
    }

    pub(crate) fn new(kind: ErrorKind) -> Error {
        Error { kind }
    }

    pub(crate) fn limit(limit: Limit) -> Error {
        Error::new(ErrorKind::LimitExceeded(limit))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.kind.fmt(f)
    }
}

impl std::error::Error for Error {}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Error {
        Error::new(kind)
    }
}

/// What went wrong, for a caller that decides what to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The text is not a `mailto:` URI (RFC 6068).
    #[error("not a mailto: URI")]
    NotMailto,
    /// The text is not an absolute `https:` URL with a host and no credentials in it.
    #[error("not an https URL without credentials")]
    NotHttpsUrl,
    /// The input is past a [`Limits`](crate::Limits) bound.
    #[error("the input is past a limit: {0}")]
    LimitExceeded(Limit),
}

/// Which of a [`Limits`](crate::Limits)'s bounds an input went past.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Limit {
    /// [`Limits::max_uri`](crate::Limits::max_uri).
    #[error("URI length")]
    Uri,
    /// [`Limits::max_recipients`](crate::Limits::max_recipients).
    #[error("recipients")]
    Recipients,
}
