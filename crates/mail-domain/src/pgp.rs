//! OpenPGP as product vocabulary: which key, whose, how far it is trusted, and
//! what reading a protected message found.
//!
//! No cryptography here. The keys themselves are parsed, made and used in `email-crypto`, which
//! also names them (`email_crypto::openpgp::Fingerprint` and `KeyId`, stored as upper-case hex
//! text); the store keeps [`PgpKey`] rows, the OS keyring keeps the secret halves
//! ([`crate::signing::SigningKeyRef`]), and these types are what passes between them.

use crate::error::ParseFingerprintError;
use email_crypto::Coverage;
use email_crypto::openpgp::{Fingerprint, KeyId};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// A key fingerprint as a person writes it: hex in either case, with any spaces removed —
/// GnuPG prints fingerprints in groups.
///
/// What the store keeps is read strictly, with `str::parse`; this is for what is typed or
/// pasted.
pub fn parse_fingerprint(text: &str) -> Result<Fingerprint, ParseFingerprintError> {
    let bytes = unhex(text)?;
    Fingerprint::try_from(bytes.as_slice()).map_err(|_| ParseFingerprintError::WrongLength {
        text: text.to_owned(),
        what: "40- or 64-digit fingerprint",
    })
}

fn unhex(text: &str) -> Result<Vec<u8>, ParseFingerprintError> {
    let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !digits.len().is_multiple_of(2) {
        return Err(ParseFingerprintError::OddDigits(text.to_owned()));
    }
    hex::decode(digits).map_err(|_| ParseFingerprintError::NotHex(text.to_owned()))
}

/// How a public key came to be here. Kept because it is part of how much to believe it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeySource {
    /// Made on this machine for one of the user's identities.
    Generated,
    /// From a file the user imported.
    Imported,
    /// Fetched from the address's domain by Web Key Directory lookup.
    Wkd,
    /// From an `Autocrypt:` header on mail the key's owner sent.
    Autocrypt,
    /// From an `Autocrypt-Gossip:` header: a third party's copy, inside an encrypted message.
    Gossip,
}

impl KeySource {
    /// How much this source says about whose key it is, highest first: the user's own action,
    /// then the address's own domain, then the owner's own mail, then someone else's.
    ///
    /// The order a merge keeps the stronger of, and the order a recipient's keys are preferred
    /// in after the user's own verification.
    pub fn rank(self) -> u8 {
        match self {
            KeySource::Generated => 4,
            KeySource::Imported => 3,
            KeySource::Wkd => 2,
            KeySource::Autocrypt => 1,
            KeySource::Gossip => 0,
        }
    }
}

/// Whether the user has confirmed a key is its owner's — by comparing fingerprints out of band.
///
/// Nothing sets [`KeyTrust::Verified`] but the user. A key arriving by any route, however good,
/// arrives unverified.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyTrust {
    #[default]
    Unverified,
    Verified,
}

/// Whether the OS keyring holds this key's secret half.
///
/// Recorded beside the public key so "which of my identities can sign" is a store query rather
/// than a keyring round trip per identity. The secret itself is never in the store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretHeld {
    #[default]
    Absent,
    Held,
}

/// One OpenPGP public key the client holds: the user's own, or a correspondent's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgpKey {
    pub fingerprint: Fingerprint,
    /// The primary key's id and every subkey's, which is what a message names a key by.
    pub key_ids: Vec<KeyId>,
    /// The user ids as written in the key: `Name <address>`, usually.
    pub user_ids: Vec<String>,
    /// The addresses the key is for, lower-cased: those in its user ids, and the address an
    /// Autocrypt header or a WKD lookup delivered it for.
    pub emails: Vec<String>,
    /// The transferable public key, binary. Never a secret key.
    pub key: Vec<u8>,
    pub source: KeySource,
    pub first_seen: Timestamp,
    pub last_seen: Timestamp,
    pub trust: KeyTrust,
    pub secret: SecretHeld,
    /// When the primary key was made, from the key itself. `None` only for a key kept before
    /// this was recorded, until the store is next opened and it is read from the key's bytes.
    #[serde(default)]
    pub created: Option<Timestamp>,
    /// When the key stops being valid, from its newest self-signature. `None` when it does not
    /// expire — or, with `created` also `None`, when that is not recorded yet.
    #[serde(default)]
    pub expires: Option<Timestamp>,
}

impl PgpKey {
    /// This record with `newer` — the same key seen again — folded in.
    ///
    /// The seen window widens; the addresses and ids are unioned; a user's verification, and a
    /// secret half once held, are kept — neither is something a later sighting can take back.
    /// The key bytes and source come from whichever sighting has the stronger source
    /// ([`KeySource::rank`]), the newer on a tie, so a copy gossiped by a third party never
    /// replaces the one the owner published.
    ///
    /// # Panics
    /// When the fingerprints differ: that is two keys, and merging them is a caller's bug.
    pub fn merged(self, newer: PgpKey) -> PgpKey {
        assert_eq!(
            self.fingerprint, newer.fingerprint,
            "merging two different keys"
        );
        let newer_wins = newer.source.rank() > self.source.rank()
            || (newer.source.rank() == self.source.rank() && newer.last_seen >= self.last_seen);
        let union = |mut a: Vec<String>, b: Vec<String>| {
            for item in b {
                if !a.contains(&item) {
                    a.push(item);
                }
            }
            a
        };
        let mut key_ids = self.key_ids.clone();
        for id in &newer.key_ids {
            if !key_ids.contains(id) {
                key_ids.push(*id);
            }
        }
        // The dates go with the bytes they were read from, unless that copy never had them.
        let (dated, other) = if newer_wins {
            (&newer, &self)
        } else {
            (&self, &newer)
        };
        let (created, expires) = if dated.created.is_some() {
            (dated.created, dated.expires)
        } else {
            (other.created, other.expires)
        };
        let (key, source) = if newer_wins {
            (newer.key, newer.source)
        } else {
            (self.key, self.source)
        };
        PgpKey {
            fingerprint: self.fingerprint,
            key_ids,
            user_ids: union(self.user_ids, newer.user_ids),
            emails: union(self.emails, newer.emails),
            key,
            source,
            first_seen: self.first_seen.min(newer.first_seen),
            last_seen: self.last_seen.max(newer.last_seen),
            trust: self.trust.max_of(newer.trust),
            secret: self.secret.max_of(newer.secret),
            created,
            expires,
        }
    }

    /// Whether the key is for `address`, compared as a whole address without regard to case.
    pub fn is_for(&self, address: &str) -> bool {
        self.emails.iter().any(|e| same_address(e, address))
    }

    /// Whether one of the key's own user ids holds `address`: what the key says of itself.
    /// [`PgpKey::is_for`] also counts the address a header or a lookup delivered it for, which
    /// whoever sent the message may have chosen.
    pub fn user_id_holds(&self, address: &str) -> bool {
        self.user_ids.iter().any(|user_id| {
            let held = user_id
                .rsplit_once('<')
                .and_then(|(_, rest)| rest.split_once('>'))
                .map_or(user_id.as_str(), |(held, _)| held);
            same_address(held, address)
        })
    }
}

/// Whether two addresses are one, compared whole and without regard to case: how a signer's key
/// or certificate is matched to a sender.
pub(crate) fn same_address(one: &str, other: &str) -> bool {
    one.trim().eq_ignore_ascii_case(other.trim())
}

impl KeyTrust {
    fn max_of(self, other: KeyTrust) -> KeyTrust {
        if self == KeyTrust::Verified || other == KeyTrust::Verified {
            KeyTrust::Verified
        } else {
            KeyTrust::Unverified
        }
    }
}

impl SecretHeld {
    fn max_of(self, other: SecretHeld) -> SecretHeld {
        if self == SecretHeld::Held || other == SecretHeld::Held {
            SecretHeld::Held
        } else {
            SecretHeld::Absent
        }
    }
}

/// What checking a message's signature found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Verification {
    /// The message carries no OpenPGP signature.
    NoSignature,
    /// Signed by the key named, and the signed bytes are the bytes here.
    Good {
        signer: Fingerprint,
        /// Whether the user has verified that key.
        trust: KeyTrust,
        coverage: Coverage,
    },
    /// Signed by the key named, the signed bytes are the bytes here, and the signer's key has
    /// been revoked since: a key is revoked when it is lost or stolen, so whoever holds it now
    /// may have made this.
    Revoked {
        signer: Fingerprint,
        coverage: Coverage,
    },
    /// Signed by the key named, the signed bytes are the bytes here, and a revocation of the key
    /// by the key it names as its designated revoker is there, which could not be checked: the
    /// revoker's key is not held. The key may be revoked.
    RevocationUnverified {
        signer: Fingerprint,
        coverage: Coverage,
    },
    /// The signature matches the bytes and the key named, and is still not accepted.
    Invalid {
        signer: Fingerprint,
        problem: SignatureProblem,
        coverage: Coverage,
    },
    /// A signature is there, and it does not match the bytes — or the key it claims.
    Bad { coverage: Coverage },
    /// Signed by a key this client does not hold, so nothing can be said either way.
    UnknownKey { issuer: KeyId, coverage: Coverage },
}

/// Why a signature that matches its bytes is not accepted: something about the signature,
/// checked at the reader's clock, or about the key that made it, checked at the moment the
/// signature says it was made (RFC 9580 section 5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureProblem {
    /// It is not a signature over a document (its type is not binary or text).
    WrongType,
    /// It states no creation time, so no time can be checked.
    NoCreationTime,
    /// It says it was made more than a day after now.
    MadeInTheFuture,
    /// The signature's own expiration time has passed.
    Expired,
    /// The key that made it is not one for signing.
    KeyCannotSign,
    /// The key that made it did not exist yet at the signature's time.
    KeyNotYetValid,
    /// The key that made it had expired by the signature's time.
    KeyExpired,
    /// The key that made it was revoked by the signature's time.
    KeyRevoked,
    /// Made with a hash too weak to mean anything: MD5, RIPEMD-160, or SHA-1 after 2020.
    WeakHash,
}

/// What opening a message's encryption found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Encryption {
    /// Not encrypted.
    NotEncrypted,
    /// Encrypted, and opened with the user's key; what is shown is the decrypted content.
    Decrypted,
    /// Encrypted to keys none of which the user holds the secret half of.
    CannotDecrypt { to: Vec<KeyId> },
    /// Encrypted to the user's key `key`, whose secret half is passphrase-protected and no
    /// passphrase (or the wrong one) was given.
    Locked { key: Fingerprint },
    /// Encrypted, to the user, and the content could not be read: damaged, tampered with, or in
    /// a form this client does not read.
    Unreadable { why: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(source: KeySource, seen: i64, bytes: &[u8]) -> PgpKey {
        let at = Timestamp::from_second(1_700_000_000 + seen).unwrap();
        PgpKey {
            fingerprint: Fingerprint::V4([7; 20]),
            key_ids: vec![KeyId::from([7; 8])],
            user_ids: vec![format!("user {seen}")],
            emails: vec!["a@example.test".to_owned()],
            key: bytes.to_vec(),
            source,
            first_seen: at,
            last_seen: at,
            trust: KeyTrust::Unverified,
            secret: SecretHeld::Absent,
            created: Some(at),
            expires: None,
        }
    }

    #[test]
    fn a_user_id_holds_its_own_address_and_no_other() {
        // (user id, address, held)
        let cases = [
            ("Bea <bea@example.test>", "BEA@example.test", true),
            ("bea@example.test", " bea@example.test ", true),
            ("Bea <bea@example.test>", "boss@example.test", false),
            (
                "boss@example.test <bea@example.test>",
                "boss@example.test",
                false,
            ),
            // Delivered for the address, and no user id of it.
            ("Mallory <mallory@example.test>", "a@example.test", false),
            ("Bea", "bea@example.test", false),
        ];
        for (user_id, address, held) in cases {
            let mut key = key(KeySource::Imported, 0, b"");
            key.user_ids = vec![user_id.to_owned()];
            assert_eq!(key.user_id_holds(address), held, "{user_id} {address}");
        }
    }

    #[test]
    fn fingerprints_are_read_as_a_person_writes_them() {
        const CASES: &[&str] = &[
            "0123456789ABCDEF0123456789ABCDEF01234567",
            "0123 4567 89ab cdef 0123  4567 89AB CDEF 0123 4567",
        ];
        for text in CASES {
            let fp = parse_fingerprint(text).unwrap();
            assert_eq!(
                fp.to_string(),
                "0123456789ABCDEF0123456789ABCDEF01234567",
                "{text}"
            );
        }
        assert!(parse_fingerprint("0123").is_err());
        assert!(parse_fingerprint("zz23456789ABCDEF0123456789ABCDEF01234567").is_err());
    }

    #[test]
    fn a_later_gossiped_copy_does_not_replace_the_owners_key() {
        let owners = key(KeySource::Autocrypt, 0, b"owner");
        let merged = owners.clone().merged(key(KeySource::Gossip, 10, b"gossip"));
        assert_eq!(merged.key, b"owner");
        assert_eq!(merged.source, KeySource::Autocrypt);
        // The window still widens: it was seen again.
        assert_eq!(merged.last_seen, key(KeySource::Gossip, 10, b"").last_seen);
        assert_eq!(merged.user_ids, vec!["user 0", "user 10"]);
    }

    #[test]
    fn a_copy_with_no_dates_takes_them_from_the_other_and_the_bytes_decide_otherwise() {
        let mut undated = key(KeySource::Imported, 0, b"old");
        undated.created = None;
        let mut dated = key(KeySource::Gossip, 5, b"gossip");
        dated.expires = Some(dated.last_seen);
        let merged = undated.clone().merged(dated.clone());
        assert_eq!(merged.key, b"old");
        assert_eq!(
            (merged.created, merged.expires),
            (dated.created, dated.expires)
        );
        // A dated copy whose bytes win keeps its own dates, a `None` expiry included.
        let newer = key(KeySource::Imported, 9, b"new");
        let merged = dated.merged(newer.clone());
        assert_eq!((merged.created, merged.expires), (newer.created, None));
    }

    #[test]
    fn a_newer_copy_from_the_same_source_replaces_the_bytes() {
        let merged =
            key(KeySource::Autocrypt, 0, b"old").merged(key(KeySource::Autocrypt, 5, b"new"));
        assert_eq!(merged.key, b"new");
    }

    #[test]
    fn verification_and_a_held_secret_survive_any_merge() {
        let mut mine = key(KeySource::Generated, 0, b"mine");
        mine.trust = KeyTrust::Verified;
        mine.secret = SecretHeld::Held;
        let merged = mine.merged(key(KeySource::Wkd, 99, b"wkd"));
        assert_eq!(merged.trust, KeyTrust::Verified);
        assert_eq!(merged.secret, SecretHeld::Held);
        assert_eq!(merged.source, KeySource::Generated);
    }

    #[test]
    fn a_key_is_for_an_address_compared_whole() {
        let k = key(KeySource::Imported, 0, b"");
        assert!(k.is_for("A@Example.TEST"));
        assert!(!k.is_for("a@example.test.evil"));
        assert!(!k.is_for("xa@example.test"));
    }
}
