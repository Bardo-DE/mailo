//! Why markup could not be sanitized.
//!
//! Every error is a fact about the input or the configuration, never the network: asking again
//! re-runs the same failure. Branch on [`Error::kind`]; the text is for people and may change.

use std::fmt;

/// The result of an operation in this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Markup was refused, or a sanitizer could not be built.
///
/// Never a panic: every byte reaching this crate came from a stranger.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The markup is larger or deeper than a [`Limits`](crate::Limits) allows. Show the message
    /// as text instead.
    #[error("the markup is past a limit: {0}")]
    LimitExceeded(Limit),
    /// A [`Builder`](crate::Builder) setting that cannot be honoured.
    #[error("invalid configuration: {0}")]
    Config(&'static str),
    /// [`Sanitizer::sanitize`](crate::Sanitizer::sanitize) was called from inside a style hook
    /// of a sanitize call on the same thread. The call is refused rather than let it corrupt
    /// the outer call's counts.
    #[error("sanitize was called from inside a style hook")]
    Reentrant,
}

/// Which of a [`Limits`](crate::Limits)'s bounds an input went past.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Limit {
    /// [`Limits::max_input`](crate::Limits::max_input).
    #[error("input size")]
    Input,
    /// [`Limits::max_depth`](crate::Limits::max_depth).
    #[error("element nesting")]
    Depth,
}
