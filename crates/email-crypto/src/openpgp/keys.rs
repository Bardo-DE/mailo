//! OpenPGP keys: reading them from files and headers, making one, and saying what one is.
//!
//! [`PublicKey`] is a transferable public key and [`SecretKey`] a transferable secret key (RFC
//! 9580 section 10), each already checked: every
//! self-signature binding its user ids and subkeys verified when it was read, so nothing past
//! this module holds a key whose parts were stitched together by someone else.

use super::rpgp::{convert_fingerprint, convert_key_id, pgp_error};
use super::{Fingerprint, KeyId};
use crate::{Error, Limits, Passphrase, Result, Rng};
use jiff::{SignedDuration, Timestamp};
use pgp::composed::{
    ArmorOptions, EncryptionCaps, KeyType, PublicOrSecret, SecretKeyParamsBuilder, SignedPublicKey,
    SignedPublicSubKey, SignedSecretKey, SubkeyParamsBuilder,
};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::Signature;
use pgp::ser::Serialize as _;
use pgp::types::{CompressionAlgorithm, KeyDetails, Password, Timestamp as PgpTimestamp};
use std::fmt;
use std::hash::{Hash, Hasher};

/// A public key — a correspondent's, or the public half of the user's own.
///
/// Equal when the same key material and signatures; hashed by fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    pub(super) inner: SignedPublicKey,
}

impl Hash for PublicKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.fingerprint().hash(state);
    }
}

/// A secret key: the user's own.
///
/// `Debug` is written by hand: a derived one would print the secret key material into every log
/// line that ever touched it. It is not `PartialEq`: comparing secrets is not something to do
/// casually, and compare [`SecretKey::fingerprint`]s when two must be told apart.
#[derive(Clone)]
pub struct SecretKey {
    pub(super) inner: SignedSecretKey,
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretKey")
            .field("fingerprint", &self.fingerprint())
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// One key read from a file: public, or secret.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Key {
    /// A public key.
    Public(Box<PublicKey>),
    /// A secret key.
    Secret(Box<SecretKey>),
}

impl PublicKey {
    /// The key's fingerprint.
    pub fn fingerprint(&self) -> Fingerprint {
        fingerprint_of(&self.inner.primary_key.fingerprint())
    }

    /// The primary key's id and every subkey's.
    pub fn key_ids(&self) -> Vec<KeyId> {
        std::iter::once(convert_key_id(&self.inner.primary_key.legacy_key_id()))
            .chain(
                self.inner
                    .public_subkeys
                    .iter()
                    .map(|sub| convert_key_id(&sub.key.legacy_key_id())),
            )
            .collect()
    }

    /// The user ids, as text. One that is not UTF-8 is left out rather than guessed at.
    pub fn user_ids(&self) -> Vec<String> {
        self.inner
            .details
            .users
            .iter()
            .filter_map(|user| user.id.as_str().map(str::to_owned))
            .collect()
    }

    /// The addresses in the user ids, lower-cased, in order, each once.
    pub fn emails(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for email in self.user_ids().iter().filter_map(|uid| address_in(uid)) {
            if !out.contains(&email) {
                out.push(email);
            }
        }
        out
    }

    /// The transferable public key, binary: what a key store keeps and Autocrypt carries.
    ///
    /// Serializing a key that was parsed or built by the library does not fail: the only error
    /// path is the writer, and a `Vec` does not refuse bytes.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        self.inner.to_bytes().unwrap_or_default()
    }

    /// The key ASCII-armored (RFC 9580 section 6).
    pub fn to_armored_string(&self) -> Result<String> {
        self.inner
            .to_armored_string(ArmorOptions::default())
            .map_err(pgp_error)
    }

    /// When the primary key was made.
    #[must_use]
    pub fn created_at(&self) -> Timestamp {
        let secs = self.inner.primary_key.created_at().as_secs();
        Timestamp::from_second(i64::from(secs)).unwrap_or_default()
    }

    /// When the key expires, by its newest self-signature — a direct-key signature or a user id
    /// binding. `None` when it does not.
    #[must_use]
    pub fn expires_at(&self) -> Option<Timestamp> {
        let details = &self.inner.details;
        let newest = details
            .direct_signatures
            .iter()
            .chain(details.users.iter().flat_map(|u| u.signatures.iter()))
            .max_by_key(|sig| sig.created().map(PgpTimestamp::as_secs).unwrap_or(0))?;
        match newest.key_expiration_time().map(|d| d.as_secs()) {
            None | Some(0) => None,
            Some(secs) => Some(self.created_at() + SignedDuration::from_secs(i64::from(secs))),
        }
    }

    /// Whether some part of this key can be encrypted to at `now`.
    #[must_use]
    pub fn can_encrypt_at(&self, now: Timestamp) -> bool {
        !super::seal::encryption_keys(self, now).is_empty()
    }

    /// The first key in `bytes`, armored or binary: what a key store holds. A secret key
    /// gives its public half.
    pub fn from_bytes(bytes: &[u8]) -> Result<PublicKey> {
        match read_keys(bytes)?.into_iter().next() {
            Some(Key::Public(key)) => Ok(*key),
            Some(Key::Secret(secret)) => Ok(secret.public()),
            None => Err(Error::openpgp("no key in the bytes")),
        }
    }
}

impl SecretKey {
    /// The key's fingerprint.
    pub fn fingerprint(&self) -> Fingerprint {
        fingerprint_of(&self.inner.primary_key.fingerprint())
    }

    /// The public half.
    #[must_use]
    pub fn public(&self) -> PublicKey {
        PublicKey {
            inner: self.inner.to_public_key(),
        }
    }

    /// Whether signing or decrypting with it needs a passphrase: its secret material is
    /// encrypted under a string-to-key specifier (RFC 9580 section 3.7).
    #[must_use]
    pub fn is_locked(&self) -> bool {
        self.inner.primary_key.secret_params().is_encrypted()
            || self
                .inner
                .secret_subkeys
                .iter()
                .any(|sub| sub.key.secret_params().is_encrypted())
    }

    /// Whether `passphrase` opens this key. Always true for a key that is not
    /// [locked](SecretKey::is_locked).
    #[must_use]
    pub fn unlocks_with(&self, passphrase: &Passphrase) -> bool {
        let password = Password::from(passphrase.expose());
        let primary = self
            .inner
            .primary_key
            .unlock(&password, |_, _| Ok(()))
            .is_ok_and(|inner| inner.is_ok());
        primary
            && self.inner.secret_subkeys.iter().all(|sub| {
                sub.key
                    .unlock(&password, |_, _| Ok(()))
                    .is_ok_and(|inner| inner.is_ok())
            })
    }

    /// The key ASCII-armored (RFC 9580 section 6). Secret material is included as it is held:
    /// in the clear for a key that is not [locked](SecretKey::is_locked).
    pub fn to_armored_string(&self) -> Result<String> {
        self.inner
            .to_armored_string(ArmorOptions::default())
            .map_err(pgp_error)
    }

    /// This key with its secret material locked by `passphrase` — the primary key and every
    /// subkey — for handing to another program.
    pub fn with_passphrase(
        &self,
        passphrase: impl Into<Passphrase>,
        rng: &mut impl Rng,
    ) -> Result<SecretKey> {
        let passphrase = passphrase.into();
        let password = Password::from(passphrase.expose());
        let mut inner = self.inner.clone();
        inner
            .primary_key
            .set_password(&mut *rng, &password)
            .map_err(pgp_error)?;
        for sub in &mut inner.secret_subkeys {
            sub.key
                .set_password(&mut *rng, &password)
                .map_err(pgp_error)?;
        }
        Ok(SecretKey { inner })
    }

    /// Read back what [`SecretKey::to_armored_string`] wrote.
    pub fn from_armored_str(text: &str) -> Result<SecretKey> {
        match read_keys(text.as_bytes())?.into_iter().next() {
            Some(Key::Secret(secret)) => Ok(*secret),
            Some(Key::Public(_)) | None => Err(Error::openpgp("there is no secret key in it")),
        }
    }
}

/// Every key in `bytes`: an armored block, several concatenated, or a binary keyring.
///
/// Each key's self-signatures are checked; a key whose user ids or subkeys are not bound by its
/// own signature is refused, named by its fingerprint, rather than imported half-trusted.
/// At most [`Limits::default`]'s input size and key count; see [`read_keys_with`].
pub fn read_keys(bytes: &[u8]) -> Result<Vec<Key>> {
    read_keys_with(bytes, &Limits::default())
}

/// As [`read_keys`], within `limits`: [`Limits::max_input`] bytes and [`Limits::max_items`]
/// keys.
pub fn read_keys_with(bytes: &[u8], limits: &Limits) -> Result<Vec<Key>> {
    limits.check_input(bytes.len())?;
    let blocks = armor_blocks(bytes);
    let mut out = Vec::new();
    if blocks.is_empty() {
        read_block(bytes, &mut out, limits)?;
    } else {
        for block in blocks {
            read_block(block, &mut out, limits)?;
        }
    }
    if out.is_empty() {
        return Err(Error::openpgp("no OpenPGP key was found"));
    }
    Ok(out)
}

fn read_block(bytes: &[u8], out: &mut Vec<Key>, limits: &Limits) -> Result<()> {
    let (keys, _) = PublicOrSecret::from_reader_many(bytes).map_err(pgp_error)?;
    for key in keys {
        limits.check_items(out.len() + 1)?;
        let key = key.map_err(pgp_error)?;
        if let Err(e) = key.verify_bindings() {
            let fingerprint = match &key {
                PublicOrSecret::Public(k) => k.primary_key.fingerprint(),
                PublicOrSecret::Secret(k) => k.primary_key.fingerprint(),
            };
            return Err(Error::openpgp(format!(
                "key {} is not bound by its own signatures: {e}",
                fingerprint_of(&fingerprint)
            )));
        }
        out.push(match key {
            PublicOrSecret::Public(inner) => Key::Public(Box::new(PublicKey { inner })),
            PublicOrSecret::Secret(inner) => Key::Secret(Box::new(SecretKey { inner })),
        });
    }
    Ok(())
}

/// The armored blocks in `bytes`, each from its `-----BEGIN PGP` line to its `-----END PGP`
/// line. Empty when there are none, which is what a binary keyring looks like.
fn armor_blocks(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while let Some(start) = find(rest, b"-----BEGIN PGP ") {
        let after = rest.get(start..).unwrap_or_default();
        let Some(end_marker) = find(after, b"-----END PGP ") else {
            break;
        };
        // To the end of the END line.
        let line_end = after
            .get(end_marker..)
            .unwrap_or_default()
            .iter()
            .position(|&b| b == b'\n')
            .map_or(after.len(), |at| end_marker + at + 1);
        out.push(after.get(..line_end).unwrap_or_default());
        rest = after.get(line_end..).unwrap_or_default();
    }
    out
}

pub(super) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Make a key for `user_id` — `Name <address>` — created at `now`.
///
/// Version 4, with an Ed25519 primary key that certifies and signs and a Curve25519 subkey that
/// encrypts: the pair every current OpenPGP implementation reads, GnuPG 2.2 included. Version 6
/// keys and the RFC 9580 Ed25519/X25519 algorithm ids are newer than much of what correspondents
/// run, and a key they cannot use is a key that does not work. The key has no passphrase; lock it
/// with [`SecretKey::with_passphrase`] to store or export it protected. The algorithms are this
/// crate's choice, fixed here; a caller that wants others builds the key with another tool and
/// reads it with [`read_keys`].
pub fn generate(user_id: &str, now: Timestamp, rng: &mut impl Rng) -> Result<SecretKey> {
    let created = timestamp(now);
    let encrypting = SubkeyParamsBuilder::default()
        .key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy))
        .can_encrypt(EncryptionCaps::All)
        .created_at(created)
        .build()
        .map_err(|e| Error::openpgp(e.to_string()))?;
    let params = SecretKeyParamsBuilder::default()
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id(user_id.to_owned())
        .created_at(created)
        .preferred_symmetric_algorithms(smallvec::smallvec![
            SymmetricKeyAlgorithm::AES256,
            SymmetricKeyAlgorithm::AES128,
        ])
        .preferred_hash_algorithms(smallvec::smallvec![
            HashAlgorithm::Sha256,
            HashAlgorithm::Sha512,
        ])
        .preferred_compression_algorithms(smallvec::smallvec![
            CompressionAlgorithm::ZLIB,
            CompressionAlgorithm::ZIP,
        ])
        .subkeys(vec![encrypting])
        .build()
        .map_err(|e| Error::openpgp(e.to_string()))?;
    let inner = params.generate(rng).map_err(pgp_error)?;
    Ok(SecretKey { inner })
}

pub(super) fn timestamp(at: Timestamp) -> PgpTimestamp {
    // OpenPGP times are unsigned 32-bit seconds; outside that range is not a time a message is
    // sent at, and clamping keeps a broken clock from failing a send.
    PgpTimestamp::from_secs(u32::try_from(at.as_second().max(0)).unwrap_or(u32::MAX))
}

fn fingerprint_of(fp: &pgp::types::Fingerprint) -> Fingerprint {
    // A parsed key's fingerprint is 20 or 32 bytes by construction; anything else is a key
    // version this library would not have parsed.
    convert_fingerprint(fp).unwrap_or(Fingerprint::V4([0; 20]))
}

/// The address in a user id: inside the last `<…>`, or the whole id when it is a bare address.
/// Lower-cased. `None` when there is no `@`.
fn address_in(user_id: &str) -> Option<String> {
    let inner = match (user_id.rfind('<'), user_id.rfind('>')) {
        (Some(open), Some(close)) if open < close => user_id.get(open + 1..close)?,
        _ => user_id,
    };
    let inner = inner.trim();
    (inner.contains('@') && !inner.contains(char::is_whitespace))
        .then(|| inner.to_ascii_lowercase())
}

/// The newest binding signature among `signatures`: the one that says what the key is for now.
pub(super) fn newest(signatures: &[Signature]) -> Option<&Signature> {
    signatures
        .iter()
        .max_by_key(|sig| sig.created().map(PgpTimestamp::as_secs).unwrap_or(0))
}

/// Whether a subkey's newest binding still holds at `now`: not expired.
pub(super) fn live(sub: &SignedPublicSubKey, now: Timestamp) -> bool {
    let Some(binding) = newest(&sub.signatures) else {
        return false;
    };
    match binding.key_expiration_time().map(|d| d.as_secs()) {
        None | Some(0) => true,
        Some(secs) => {
            let created = i64::from(sub.key.created_at().as_secs());
            now.as_second() < created + i64::from(secs)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_out_of_a_user_id() {
        const CASES: &[(&str, Option<&str>)] = &[
            ("Joe Doe <Joe.Doe@Example.ORG>", Some("joe.doe@example.org")),
            ("joe@example.org", Some("joe@example.org")),
            ("Joe Doe", None),
            ("Joe <not an address>", None),
        ];
        for (uid, expected) in CASES {
            assert_eq!(address_in(uid).as_deref(), *expected, "{uid}");
        }
    }

    #[test]
    fn armored_blocks_are_found_one_by_one() {
        let text = b"junk\n-----BEGIN PGP PUBLIC KEY BLOCK-----\nA\n-----END PGP PUBLIC KEY BLOCK-----\n\
                     between\n-----BEGIN PGP PUBLIC KEY BLOCK-----\nB\n-----END PGP PUBLIC KEY BLOCK-----\n";
        let blocks = armor_blocks(text);
        assert_eq!(blocks.len(), 2);
        assert!(blocks[1].starts_with(b"-----BEGIN") && blocks[1].ends_with(b"BLOCK-----\n"));
        assert!(armor_blocks(b"\x99\x01binary").is_empty());
    }
}
