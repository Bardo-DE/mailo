//! S/MIME 4.0 for mail (RFC 8551): certificates (RFC 8550), CMS (RFC 5652), PKCS#12 identities.
//!
//! Built on the RustCrypto crates — `cms`, `x509-cert`, `der`, `rsa`, `p256`/`p384`, `aes`,
//! `cbc`, `aes-gcm`, `sha2` — all MIT OR Apache-2.0 and pure. Like the rest of this crate: the
//! random number generator and every instant are arguments, keys and trust anchors arrive as
//! values, and nothing here reads a keyring, a store, the system's certificate bundle or a
//! socket. the caller decides which certificates and keys to hand in, and reads the
//! keyring and the system's trust anchors.
//!
//! Sending is [`sign`], [`encrypt`] and [`sign_and_encrypt`]; reading is [`open`]; identities
//! come from [`Identity::from_pkcs12`]. Decrypted content only ever leaves this module as the
//! return value of [`open`] — it is the caller's to show and not to keep.
//!
//! What this does not do: fetch revocation information (no OCSP, no CRL download — nothing here
//! touches the network, and a certificate's revocation is therefore never known), key agreement
//! recipients (an elliptic-curve certificate can sign and be verified, but mail cannot be
//! encrypted to it or decrypted by it here), RSASSA-PSS signatures, and header protection
//! (RFC 8551 §3.1's wrapped `message/rfc822`): the subject of an encrypted message travels in
//! the clear, as every S/MIME client has always sent it.

// The certificate's name is a plain value, there with no format on. Everything else needs the
// `smime` feature.
#[cfg(feature = "smime")]
mod asn1;
#[cfg(feature = "smime")]
mod ber;
#[cfg(feature = "smime")]
mod cert;
#[cfg(feature = "smime")]
mod chain;
#[cfg(feature = "smime")]
mod decrypt;
mod fingerprint;
#[cfg(feature = "smime")]
mod keys;
#[cfg(feature = "smime")]
mod open;
#[cfg(feature = "smime")]
mod pkcs12;
#[cfg(feature = "smime")]
mod seal;
#[cfg(feature = "smime")]
mod sign;
#[cfg(feature = "smime")]
mod verdict;
#[cfg(feature = "smime")]
mod verify;

#[cfg(feature = "smime")]
pub use cert::{Certificate, read_certs, read_certs_with};
#[cfg(feature = "vmc")]
pub(crate) use chain::chain_to_anchor;
pub use fingerprint::Fingerprint;
#[cfg(feature = "smime")]
pub use keys::{Identity, KeyAlgorithm, PrivateKey};
#[cfg(feature = "smime")]
pub use open::{Keys, Opened, RecipientId, Signer, open, open_with, recipients};
#[cfg(feature = "smime")]
pub use seal::{Options, encrypt, sign, sign_and_encrypt};
#[cfg(feature = "smime")]
pub use verdict::{
    BadSignature, CertProblem, Encryption, MalformedSignature, ObjectIdentifier, UnreadableReason,
    Verification,
};

#[cfg(feature = "smime")]
fn smime_error(what: &str, e: impl std::fmt::Display) -> crate::Error {
    crate::Error::smime(format!("{what}: {e}"))
}
