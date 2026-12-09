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

pub mod autocrypt;
mod identifier;
mod keys;
mod open;
mod seal;
pub mod wkd;

pub use identifier::{Fingerprint, KeyId};
pub use keys::{Key, PublicKey, SecretKey, generate, read_keys, read_keys_with};
pub use open::{Encryption, Opened, Verification, open, open_with, recipients};
pub use seal::{Options, PROTECTED_HEADERS, encrypt, sign, sign_and_encrypt};

use crate::{Error, Passphrase};

/// A secret key offered for signing or decryption, with the passphrase to try on it.
///
/// The passphrase is empty for a key that has none, and for one whose passphrase has not been
/// asked for yet — which [`open`] reports as [`Encryption::Locked`]. `Debug` prints the key's
/// fingerprint and nothing secret.
#[derive(Debug, Clone)]
pub struct Unlocking {
    key: SecretKey,
    passphrase: Passphrase,
}

impl Unlocking {
    /// `key`, to be unlocked with `passphrase`.
    pub fn new(key: SecretKey, passphrase: impl Into<Passphrase>) -> Unlocking {
        Unlocking {
            key,
            passphrase: passphrase.into(),
        }
    }

    /// The secret key.
    #[must_use]
    pub fn key(&self) -> &SecretKey {
        &self.key
    }

    /// The passphrase offered for it.
    #[must_use]
    pub fn passphrase(&self) -> &Passphrase {
        &self.passphrase
    }
}

/// The keys [`open`] may use.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Keys {
    /// Public keys to check signatures against.
    pub public: Vec<PublicKey>,
    /// The user's secret keys that the message is encrypted to, from [`recipients`].
    pub secret: Vec<Unlocking>,
}

impl Keys {
    /// `public` keys to check signatures against, and `secret` keys to decrypt with.
    #[must_use]
    pub fn new(public: Vec<PublicKey>, secret: Vec<Unlocking>) -> Keys {
        Keys { public, secret }
    }
}

fn pgp_error(e: pgp::errors::Error) -> Error {
    Error::openpgp(e.to_string())
}

fn convert_fingerprint(fp: &pgp::types::Fingerprint) -> Option<Fingerprint> {
    Fingerprint::from_bytes(fp.as_bytes())
}

fn convert_key_id(id: &pgp::types::KeyId) -> KeyId {
    let mut bytes = [0u8; 8];
    // A key id is eight bytes by construction; a shorter slice leaves the rest zero.
    let raw: &[u8] = id.as_ref();
    for (to, from) in bytes.iter_mut().zip(raw) {
        *to = *from;
    }
    KeyId::from(bytes)
}
