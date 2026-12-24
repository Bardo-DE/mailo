//! OpenPGP's effects: secret keys in and out of the OS keyring, and keys learnt from mail.
//!
//! The cryptography is `email_crypto::openpgp`'s and is pure. What happens here is what it cannot
//! do: read and write the keyring, and write what arriving mail taught to the store. Nothing
//! here decrypts anything — mail is decrypted when the reader opens it, never as it arrives.

use crate::runtime::RuntimeError;
use crate::runtime::crypto::{timestamp, to_domain};
use crate::runtime::reading;
use email_crypto::openpgp::{Fingerprint, SecretKey};
use jiff::Timestamp;
use mail_auth::Vault;
use mail_auth::{KeyKind, UnusableCredential};
use mail_domain::AccountId;
use mail_domain::KeySource;
use mail_domain::autocrypt::{self, effective_date};
use mail_domain::signing::{SigningKeyId, SigningKeyRef, SigningSecret};
use mail_store::key::pgp;
use mail_store::{Store, Write};

fn entry(account: AccountId, fingerprint: Fingerprint) -> SigningKeyRef {
    SigningKeyRef {
        account,
        key: SigningKeyId::OpenPgp(fingerprint),
    }
}

/// The secret key with `fingerprint`, from the keyring.
pub async fn secret_key(
    secrets: &Vault,
    account: AccountId,
    fingerprint: Fingerprint,
) -> Result<SecretKey, RuntimeError> {
    match secrets.signing_key(&entry(account, fingerprint)).await? {
        SigningSecret::OpenPgp(armored) => {
            Ok(SecretKey::from_armored_str(&armored, &reading::crypto())?)
        }
        SigningSecret::SmimeKey(_) | SigningSecret::Relay(_) => {
            Err(UnusableCredential::HoldsSomethingElse {
                kind: KeyKind::OpenPgp,
                fingerprint: fingerprint.to_string(),
            }
            .into())
        }
    }
}

/// Keep `key`'s secret half in the keyring, as it is — passphrase-protected if it was.
pub async fn keep_secret_key(
    secrets: &Vault,
    account: AccountId,
    key: &SecretKey,
) -> Result<(), RuntimeError> {
    Ok(secrets
        .set_signing_key(
            &entry(account, key.fingerprint()),
            &SigningSecret::OpenPgp(key.to_armored_string()?.as_str().to_owned()),
        )
        .await?)
}

/// Remove the secret half of `fingerprint` from the keyring. Already gone is success.
pub async fn forget_secret_key(
    secrets: &Vault,
    account: AccountId,
    fingerprint: Fingerprint,
) -> Result<(), RuntimeError> {
    Ok(secrets
        .delete_signing_key(&entry(account, fingerprint))
        .await?)
}

/// Keep what an encrypted message's `Autocrypt-Gossip` headers said, for the addresses it was
/// sent to. Gossip about anyone else is ignored: a sender may only vouch for its own recipients.
pub async fn learn_gossip(
    store: &Store,
    gossip: &[email_crypto::openpgp::autocrypt::Header],
    recipients: &[String],
    date: Option<Timestamp>,
    arrived: Timestamp,
) -> Result<(), RuntimeError> {
    let at = effective_date(date, arrived);
    let mut write = store.write().await?;
    let mut changed = false;
    for header in gossip.iter().filter(|header| {
        recipients
            .iter()
            .any(|r| r.trim().eq_ignore_ascii_case(&header.addr))
    }) {
        let before = mail_store::key::autocrypt::get(&mut write, &header.addr).await?;
        let fingerprint = header.key.fingerprint();
        let after = autocrypt::gossip(before.clone(), &header.addr, fingerprint, at);
        if Some(&after) != before.as_ref() {
            changed |= keep(
                &mut write,
                to_domain::pgp_key(&header.key, KeySource::Gossip, at, &[&header.addr])?,
            )
            .await?;
            mail_store::key::autocrypt::put(&mut write, &after).await?;
        }
    }
    write.commit().await?;
    if changed {
        crate::runtime::epoch::keys_changed();
    }
    Ok(())
}

/// Keep `record`. Whether it is a change to the keys held ([`crate::runtime::epoch`]): a key not
/// held before, or one whose bytes or addresses are new.
async fn keep(write: &mut Write, record: mail_domain::PgpKey) -> Result<bool, RuntimeError> {
    let before = pgp::get(write, record.fingerprint).await?;
    let after = pgp::put(write, record).await?;
    Ok(before.is_none_or(|b| b.key != after.key || b.emails != after.emails))
}

/// Read the dates of every kept key that has none recorded — those kept before they were — from
/// the key's own bytes, and keep them. How many were dated. Once per key: after it, the query
/// finds nothing to do. A key whose bytes no longer parse is left as it is.
pub async fn date_keys(store: &Store) -> Result<usize, RuntimeError> {
    let mut write = store.write().await?;
    let undated = pgp::list(&mut write)
        .await?
        .into_iter()
        .filter(|key| key.created.is_none());
    let mut dated = 0;
    for key in undated {
        let Ok(cert) = email_crypto::openpgp::PublicKey::from_bytes(&key.key, &reading::crypto())
        else {
            continue;
        };
        pgp::put(
            &mut write,
            mail_domain::PgpKey {
                created: Some(timestamp(cert.created_at())),
                expires: cert.expires_at().map(timestamp),
                ..key
            },
        )
        .await?;
        dated += 1;
    }
    write.commit().await?;
    Ok(dated)
}
