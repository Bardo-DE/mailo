//! What a signing key is, as the vault keeps it: an OpenPGP secret key or an S/MIME private key,
//! under the name of the key.
//!
//! The shape and the names are frozen: entries written by every earlier build keep reading, so
//! they are those of `tests/fixtures/keyring/`, whatever types the rest of mailo holds a key in.

use mail_domain::signing::{SigningKeyId, SigningKeyRef, SigningSecret};
use serde::{Deserialize, Serialize};

/// What one entry holds, as it is written.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub(super) enum Stored {
    #[serde(rename = "openpgp")]
    OpenPgp(String),
    #[serde(rename = "smime_key")]
    SmimeKey(String),
    #[serde(rename = "relay_key")]
    RelayKey(String),
}

// Written by hand, like every secret's: a derived Debug would print it.
impl std::fmt::Debug for Stored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Stored(<redacted>)")
    }
}

impl From<Stored> for SigningSecret {
    fn from(stored: Stored) -> Self {
        match stored {
            Stored::OpenPgp(armored) => SigningSecret::OpenPgp(armored),
            Stored::SmimeKey(pem) => SigningSecret::SmimeKey(pem),
            Stored::RelayKey(key) => SigningSecret::Relay(key),
        }
    }
}

impl From<&SigningSecret> for Stored {
    fn from(secret: &SigningSecret) -> Self {
        match secret {
            SigningSecret::OpenPgp(armored) => Stored::OpenPgp(armored.clone()),
            SigningSecret::SmimeKey(pem) => Stored::SmimeKey(pem.clone()),
            SigningSecret::Relay(key) => Stored::RelayKey(key.clone()),
        }
    }
}

/// The keyring user of a signing key: named by the key alone (see [`SigningKeyId`] for why the
/// account is not part of it). No account's entry can collide with it, which are
/// `{account}/{slot}`.
pub(super) fn user(key: &SigningKeyRef) -> String {
    match key.key {
        SigningKeyId::OpenPgp(fingerprint) => format!("openpgp:{fingerprint}"),
        SigningKeyId::Smime(fingerprint) => format!("smime:{fingerprint}"),
        SigningKeyId::PrivacyRelay => "privacy-relay".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::id::account_id_from_uuid;

    /// Entries every earlier build wrote. They are never regenerated: if one stops decoding, or
    /// decodes to something that writes back differently, a person's saved keys are gone.
    const FROZEN: &[(&str, &str)] = &[
        (
            "openpgp.json",
            include_str!("../../../tests/fixtures/keyring/openpgp.json"),
        ),
        (
            "smime.json",
            include_str!("../../../tests/fixtures/keyring/smime.json"),
        ),
    ];

    #[test]
    fn every_frozen_entry_still_reads_and_writes_back_unchanged() {
        for (name, text) in FROZEN {
            let before: serde_json::Value = serde_json::from_str(text).expect(name);
            let entries: Vec<Stored> = serde_json::from_str(text).expect(name);
            assert!(!entries.is_empty(), "{name}");
            let after = serde_json::to_value(&entries).expect(name);
            assert_eq!(before, after, "{name}");
        }
    }

    #[test]
    fn a_key_is_named_by_its_kind_and_fingerprint_and_the_relay_by_its_own_name() {
        let account = account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000c0de"));
        let named = |key| {
            user(&SigningKeyRef {
                account: account.clone(),
                key,
            })
        };
        assert_eq!(
            named(SigningKeyId::OpenPgp(
                email_crypto::openpgp::Fingerprint::V4([7; 20])
            )),
            format!(
                "openpgp:{}",
                email_crypto::openpgp::Fingerprint::V4([7; 20])
            )
        );
        assert_eq!(named(SigningKeyId::PrivacyRelay), "privacy-relay");
        assert!(
            named(SigningKeyId::Smime(email_crypto::smime::Fingerprint::from(
                [2; 32]
            )))
            .starts_with("smime:")
        );
    }
}
