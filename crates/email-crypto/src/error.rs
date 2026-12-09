//! Why a key, a certificate or a message could not be read or made.
//!
//! Every error is a fact about the bytes or the keys, never the network: asking again re-runs
//! the same failure on the same input. Branch on [`Error::kind`]; the text of [`Display`] and of
//! [`source`](std::error::Error::source) is for people and may change.
//!
//! [`Display`]: std::fmt::Display

use std::fmt;

/// The result of an operation in this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A key, a certificate or a message did not hold together, or could not be made.
///
/// Never a panic: every byte reaching this crate came off a network a stranger controls.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl Error {
    /// Why it failed.
    #[must_use]
    pub fn kind(&self) -> &ErrorKind {
        &self.kind
    }

    pub(crate) fn new(kind: ErrorKind) -> Error {
        Error { kind, source: None }
    }

    pub(crate) fn with_source(
        kind: ErrorKind,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Error {
        Error {
            kind,
            source: Some(source.into()),
        }
    }

    /// Data of `format` that does not hold together, with what was wrong with it.
    pub(crate) fn malformed(
        format: Format,
        why: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Error {
        Error::with_source(ErrorKind::Malformed(format), why)
    }

    /// A valid structure of `format` that this crate does not handle, with what it was.
    #[cfg(feature = "smime")]
    pub(crate) fn unsupported(
        format: Format,
        what: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Error {
        Error::with_source(ErrorKind::Unsupported(format), what)
    }

    /// An input that goes past `limit`.
    pub(crate) fn limit(limit: Limit) -> Error {
        Error::new(ErrorKind::LimitExceeded(limit))
    }

    /// OpenPGP data that does not hold together.
    #[cfg(feature = "openpgp")]
    pub(crate) fn openpgp(why: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Error {
        Error::malformed(Format::OpenPgp, why)
    }

    /// S/MIME data that does not hold together.
    #[cfg(feature = "smime")]
    pub(crate) fn smime(why: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Error {
        Error::malformed(Format::Smime, why)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.source {
            Some(source) => write!(f, "{}: {source}", self.kind),
            None => self.kind.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn std::error::Error + 'static))
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Error {
        Error::new(kind)
    }
}

/// What went wrong, for a caller that decides what to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Data that is not a well-formed key, certificate, message or file of this format.
    #[error("malformed {0} data")]
    Malformed(Format),
    /// Well-formed data using something this crate does not handle: an algorithm, a recipient
    /// kind or a file feature.
    #[error("unsupported {0} feature")]
    Unsupported(Format),
    /// An OpenPGP secret key needs its passphrase, and none was given or the one given is wrong.
    /// `fingerprint` is the key's, in upper-case hex.
    #[error("the OpenPGP key {fingerprint} needs its passphrase")]
    KeyLocked {
        /// The key's fingerprint, in upper-case hex.
        fingerprint: String,
    },
    /// A key has no part that can sign (RFC 9580 section 5.2.3.29, key flags).
    #[error("the key {fingerprint} cannot sign")]
    CannotSign {
        /// The key's fingerprint, in upper-case hex.
        fingerprint: String,
    },
    /// Encryption was asked for with no key or certificate to encrypt to.
    #[error("there is nobody to encrypt to")]
    NoRecipients,
    /// A recipient's key or certificate cannot be encrypted to: revoked, expired, sign-only, or
    /// of a kind this crate does not encrypt with.
    #[error("{fingerprint} cannot be encrypted to")]
    CannotEncryptTo {
        /// The key's or certificate's fingerprint, in upper-case hex.
        fingerprint: String,
    },
    /// A PKCS#12 file's password is wrong.
    #[error("that password does not open the PKCS#12 file")]
    WrongPassword,
    /// A private key is not the one a certificate certifies.
    #[error("that private key does not belong to that certificate")]
    KeyCertMismatch,
    /// The input is larger or deeper than a [`Limits`](crate::Limits) allows.
    #[error("the input is past a limit: {0}")]
    LimitExceeded(Limit),
}

/// Which format an error is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Format {
    /// OpenPGP (RFC 9580) and PGP/MIME (RFC 3156).
    #[error("OpenPGP")]
    OpenPgp,
    /// S/MIME (RFC 8551), CMS (RFC 5652) and X.509 (RFC 5280).
    #[error("S/MIME")]
    Smime,
    /// PKCS#12 (RFC 7292).
    #[error("PKCS#12")]
    Pkcs12,
}

/// Which of a [`Limits`](crate::Limits)'s bounds an input went past.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Limit {
    /// [`Limits::max_input`](crate::Limits::max_input).
    #[error("input size")]
    Input,
    /// [`Limits::max_parts`](crate::Limits::max_parts).
    #[error("number of MIME parts")]
    Parts,
    /// [`Limits::max_items`](crate::Limits::max_items).
    #[error("number of keys or certificates")]
    Items,
    /// [`Limits::rsa_bits`](crate::Limits::rsa_bits).
    #[error("RSA key size")]
    RsaBits,
    /// [`Limits::max_kdf_iterations`](crate::Limits::max_kdf_iterations).
    #[error("key derivation iterations")]
    KdfIterations,
}
