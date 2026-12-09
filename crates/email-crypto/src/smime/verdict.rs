//! What reading an S/MIME message found: whether its signature holds, why a certificate is not
//! believed, and what its encryption was.

use super::Fingerprint;
use crate::Coverage;
use jiff::Timestamp;

/// One reason a signature that matches its bytes is still not believed: something wrong with
/// the certificate that made it (RFC 8550 section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CertProblem {
    /// No chain of issuers leads from it to a trust anchor.
    Untrusted,
    /// It, or an issuer in its chain, had expired at the moment it was checked for: the signing
    /// time the message states, or now when it states none.
    Expired {
        /// When it expired.
        not_after: Timestamp,
    },
    /// It, or an issuer in its chain, was not yet valid at that moment.
    NotYetValid {
        /// When it becomes valid.
        not_before: Timestamp,
    },
    /// Its key usage or extended key usage does not allow signing mail (RFC 8550 section 4.4).
    NotForEmail,
    /// It does not name the address the message is from.
    NotFrom {
        /// The address the message is from.
        from: String,
    },
}

/// Why a signature does not hold at all.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BadSignature {
    /// The content's digest is not the one the signature covers: the message was changed after
    /// it was signed.
    Altered,
    /// The signature does not verify with the key of the certificate it names: forged, or
    /// damaged.
    Forged,
    /// Made with an algorithm too weak to mean anything now: MD5, or SHA-1 after 2020.
    Weak {
        /// The algorithm's name.
        algorithm: String,
    },
    /// Made with an algorithm this library does not check.
    Unsupported {
        /// The algorithm's name.
        algorithm: String,
    },
    /// The signature could not be read.
    Malformed {
        /// What was wrong with it, for a person to read: not to branch on.
        why: String,
    },
}

/// What checking a message's S/MIME signature found.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Verification {
    /// The message carries no S/MIME signature.
    NoSignature,
    /// Signed by the certificate named, the signed bytes are the bytes here, and the certificate
    /// chains to a trust anchor, was valid, is for mail, and names the sender.
    Good {
        /// The fingerprint of the signer's certificate.
        signer: Fingerprint,
        /// How much of the message the signature covers.
        coverage: Coverage,
    },
    /// The signed bytes are the bytes here, and the certificate falls short: each problem named.
    Doubtful {
        /// The fingerprint of the signer's certificate.
        signer: Fingerprint,
        /// Each thing wrong with the certificate.
        problems: Vec<CertProblem>,
        /// How much of the message the signature covers.
        coverage: Coverage,
    },
    /// A signature is there and does not hold.
    Bad {
        /// Why it does not hold.
        why: BadSignature,
        /// How much of the message it claims to cover.
        coverage: Coverage,
    },
    /// Signed by a certificate neither the message nor the caller holds, so nothing can be said
    /// either way.
    UnknownSigner {
        /// How much of the message the signature covers.
        coverage: Coverage,
    },
}

/// What opening a message's S/MIME encryption found.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Encryption {
    /// Not encrypted.
    NotEncrypted,
    /// Encrypted, and opened with a key given; what comes back is the decrypted content.
    ///
    /// The encryption did not prove the content unchanged (CBC, which is most S/MIME mail): a
    /// changed ciphertext decrypts to changed text, and remote content in it could carry the rest
    /// of the message away (EFAIL, 2018).
    Decrypted,
    /// As [`Encryption::Decrypted`], by encryption that also proved the content unchanged
    /// (AES-GCM in authenticated enveloped data, RFC 5083).
    DecryptedAuthenticated,
    /// Encrypted to certificates none of which is one of the identities given, each named as the
    /// message names it: its issuer and serial number, or its subject key identifier.
    CannotDecrypt {
        /// The certificates it is encrypted to, as the message names them.
        to: Vec<String>,
    },
    /// Encrypted to an identity given, and the content could not be read: damaged, tampered
    /// with, or with an algorithm this library refuses or does not read.
    Unreadable {
        /// What went wrong, for a person to read: not to branch on.
        why: String,
    },
}
