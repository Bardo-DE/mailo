//! Why a TXT string is not a record this crate will use.

use std::fmt;

/// The result of an operation in this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A TXT string was refused.
///
/// Never a panic: every byte reaching this crate came out of DNS.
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
    /// It does not open with `v=BIMI1`.
    #[error("not a BIMI record")]
    NotBimi,
    /// It is not a DMARC record with a policy this crate reads.
    #[error("not a DMARC record")]
    NotDmarc,
    /// A tag appears twice.
    #[error("the tag {0} appears twice")]
    Repeated(String),
    /// `l=` or `a=` is not a single `https:` URL without credentials.
    #[error("{0:?} is not a single https URL")]
    NotHttps(String),
    /// The record is longer than [`MAX_RECORD_LEN`](crate::MAX_RECORD_LEN).
    #[error("the record is too long")]
    TooLong,
}
