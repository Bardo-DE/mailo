//! What [`open`](super::open) is given: the keys it may use, and the passphrases to try on them.

use super::{PublicKey, SecretKey};
use crate::Passphrase;

/// A secret key offered for signing or decryption, with the passphrase to try on it.
///
/// The passphrase is empty for a key that has none, and for one whose passphrase has not been
/// asked for yet — which [`open`](super::open) reports as
/// [`Encryption::Locked`](super::Encryption::Locked). `Debug` prints the key's fingerprint and
/// nothing secret.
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

/// The keys [`open`](super::open) may use.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Keys {
    /// Public keys to check signatures against.
    pub public: Vec<PublicKey>,
    /// The user's secret keys that the message is encrypted to, from
    /// [`recipients`](super::recipients).
    pub secret: Vec<Unlocking>,
}

impl Keys {
    /// `public` keys to check signatures against, and `secret` keys to decrypt with.
    #[must_use]
    pub fn new(public: Vec<PublicKey>, secret: Vec<Unlocking>) -> Keys {
        Keys { public, secret }
    }
}
