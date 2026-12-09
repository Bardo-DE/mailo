//! OpenPGP for mail: keys (RFC 9580), PGP/MIME (RFC 3156) and inline PGP, Autocrypt, Web Key
//! Directory.
//!
//! Built on rPGP (the `pgp` crate, MIT OR Apache-2.0). Pure like the rest of this crate: the
//! random number generator and every instant are arguments, keys arrive as values, and nothing
//! here reads a keyring, a store or a socket. The caller decides which keys to hand in
//! and fetches from Web Key Directories.
//!
//! Sending is [`sign`], [`encrypt`] and [`sign_and_encrypt`]; reading is [`open`], which takes
//! a received message apart, and [`recipients`], which says whom it is encrypted to. Decrypted
//! content only ever leaves this module as the return value of [`open`] — it is the caller's to
//! show and not to keep.

// The names and the Autocrypt preference are plain values, there with no format on. Everything
// else needs the `openpgp` feature.
pub mod autocrypt;
mod identifier;
#[cfg(feature = "openpgp")]
mod keys;
#[cfg(feature = "openpgp")]
mod open;
#[cfg(feature = "openpgp")]
mod rpgp;
#[cfg(feature = "openpgp")]
mod seal;
#[cfg(feature = "openpgp")]
mod unlocking;
#[cfg(feature = "openpgp")]
#[cfg_attr(docsrs, doc(cfg(feature = "openpgp")))]
pub mod wkd;

pub use identifier::{Fingerprint, KeyId};
#[cfg(feature = "openpgp")]
pub use keys::{Key, PublicKey, SecretKey, generate, read_keys, read_keys_with};
#[cfg(feature = "openpgp")]
pub use open::{Encryption, Opened, UnreadableReason, Verification, open, open_with, recipients};
#[cfg(feature = "openpgp")]
pub use seal::{Options, PROTECTED_HEADERS, encrypt, sign, sign_and_encrypt};
#[cfg(feature = "openpgp")]
pub use unlocking::{Keys, Unlocking};
