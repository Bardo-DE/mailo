//! Key management: make a key for an identity, import and export keys, forget one, mark one
//! verified — and find the key to use for an address.
//!
//! Public keys go to the store, secret halves to the OS keyring through `crate::runtime::pgp`.
//! Nothing here writes a secret key anywhere else.

use super::{PgpError, epoch_changed};
use crate::error::Logged;
use crate::runtime::crypto::{instant, to_domain};
use crate::runtime::reading;
use email_crypto::openpgp::{self, Fingerprint, PublicKey, SecretKey, Transferable};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::protection::{Ask, WithSecret};
use mail_store::{SqliteStore, Store};

/// An identity of the user's, found by its address on any account.
pub(crate) fn identity_for(store: &SqliteStore, address: &str) -> Option<Identity> {
    store
        .identity_for_address(address)
        .or_log("an identity could not be looked up by its address")
        .flatten()
}

/// The user's own key for `address`: one whose secret half the keyring holds, best first.
pub fn own_key(store: &SqliteStore, address: &str) -> Result<Option<PgpKey>, PgpError> {
    Ok(store
        .pgp_keys_for(address)?
        .into_iter()
        .find(|k| k.secret == SecretHeld::Held))
}

/// The key to encrypt to for `address` at `now`: the best of its keys that can be encrypted to.
pub fn key_for(
    store: &SqliteStore,
    address: &str,
    now: Timestamp,
) -> Result<Option<(PgpKey, PublicKey)>, PgpError> {
    for key in store.pgp_keys_for(address)? {
        let Ok(cert) = PublicKey::from_bytes(&key.key, &reading::crypto()) else {
            continue;
        };
        let cert = with_revokers(store, cert)?;
        if cert.can_encrypt_at(instant(now)) {
            return Ok(Some((key, cert)));
        }
    }
    Ok(None)
}

/// `cert` with the revocations by its designated revokers checked against the keys mailo holds.
///
/// A key that names a revoker and carries a revocation by it is not encrypted to until that
/// revocation is checked: it holds when the revoker's key is among those held, and the key is
/// then refused; it is dropped when it does not verify. With the revoker's key not held, the
/// revocation stays unchecked and `email_crypto` refuses to encrypt to the key. The keys are
/// read only for a key that needs them.
pub(crate) fn with_revokers(store: &SqliteStore, cert: PublicKey) -> Result<PublicKey, PgpError> {
    if !cert.revocation_unverified() {
        return Ok(cert);
    }
    let held: Vec<PublicKey> = store
        .pgp_keys()?
        .iter()
        // a key that does not parse revokes nothing
        .filter_map(|key| PublicKey::from_bytes(&key.key, &reading::crypto()).ok())
        .collect();
    Ok(cert.with_revokers(&held))
}

/// Make a key for the identity with address `address`, keep its secret half in the keyring and
/// its public half in the store.
///
/// Refused when the identity already has a key of its own: a second one would silently become
/// the one used, and mail encrypted to the first would still need the first.
pub fn generate(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    address: &str,
    now: Timestamp,
) -> Result<PgpKey, PgpError> {
    let identity =
        identity_for(store, address).ok_or_else(|| PgpError::NoIdentity(address.to_owned()))?;
    if let Some(held) = own_key(store, &identity.from.email)? {
        return Err(PgpError::AlreadyHasKey {
            address: identity.from.email.to_string(),
            fingerprint: held.fingerprint,
        });
    }
    let user_id = identity.from.user_id();
    let secret = openpgp::generate(&user_id, instant(now), &mut rand::rngs::OsRng)?;
    crate::runtime::pgp::keep_secret_key(secrets, identity.account, &secret)?;
    let mut record = to_domain::pgp_key(
        &secret.public(),
        KeySource::Generated,
        now,
        &[identity.from.email.as_str()],
    )?;
    record.secret = SecretHeld::Held;
    let kept = store.put_pgp_key(record)?;
    epoch_changed();
    Ok(kept)
}

/// How an imported secret key is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    /// Usable as it is: the OS keyring is its protection.
    Open,
    /// Behind a passphrase of its own.
    Passphrase,
}

/// What importing a file did, key by key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub key: PgpKey,
    /// Whether its secret half was imported too, and how it is protected.
    pub secret: Option<Lock>,
}

/// Import every key in `bytes` — an armored block, several, or a binary keyring.
///
/// Public keys go to the store as [`KeySource::Imported`]. A secret key goes to the keyring as it
/// is, passphrase and all, when one of the user's identities has an address on it; one that is
/// nobody's here is refused rather than kept, since there is no identity it could sign for.
pub fn import(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    bytes: &[u8],
    now: Timestamp,
) -> Result<Vec<Imported>, PgpError> {
    let mut out = Vec::new();
    for key in openpgp::read_keys(bytes, &reading::crypto())? {
        match key {
            Transferable::Public(cert) => {
                let kept =
                    store.put_pgp_key(to_domain::pgp_key(&cert, KeySource::Imported, now, &[])?)?;
                out.push(Imported {
                    key: kept,
                    secret: None,
                });
            }
            Transferable::Secret(secret) => out.push(import_secret(store, secrets, &secret, now)?),
            // A kind of key this program does not know is not imported.
            _ => {}
        }
    }
    epoch_changed();
    Ok(out)
}

fn import_secret(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    secret: &SecretKey,
    now: Timestamp,
) -> Result<Imported, PgpError> {
    let public = secret.public();
    let identity = public
        .emails()
        .iter()
        .find_map(|email| identity_for(store, email))
        .ok_or_else(|| PgpError::NotYours {
            fingerprint: secret.fingerprint(),
            addresses: public.emails(),
        })?;
    crate::runtime::pgp::keep_secret_key(secrets, identity.account, secret)?;
    let mut record = to_domain::pgp_key(&public, KeySource::Imported, now, &[])?;
    record.secret = SecretHeld::Held;
    Ok(Imported {
        key: store.put_pgp_key(record)?,
        secret: Some(if secret.is_locked() {
            Lock::Passphrase
        } else {
            Lock::Open
        }),
    })
}

/// A key named by its fingerprint, or by an address it is for.
pub fn find(store: &SqliteStore, named: &str) -> Result<PgpKey, PgpError> {
    if let Ok(fingerprint) = parse_fingerprint(named) {
        return store
            .pgp_key(fingerprint)?
            .ok_or_else(|| PgpError::NoKey(named.to_owned()));
    }
    store
        .pgp_keys_for(named)?
        .into_iter()
        .next()
        .ok_or_else(|| PgpError::NoKey(named.to_owned()))
}

/// The public key, armored.
pub fn export_public(key: &PgpKey) -> Result<String, PgpError> {
    Ok(PublicKey::from_bytes(&key.key, &reading::crypto())?.to_armored_string()?)
}

/// The secret key, armored, from the keyring. Only for a key whose secret half is held.
pub fn export_secret(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    key: &PgpKey,
) -> Result<String, PgpError> {
    if key.secret != SecretHeld::Held {
        return Err(PgpError::NoSecret(key.fingerprint));
    }
    let account = account_of(store, key);
    let secret = crate::runtime::pgp::secret_key(secrets, account, key.fingerprint)?;
    Ok(secret.to_armored_string()?.as_str().to_owned())
}

/// Forget a key: its row, and — when confirmed — its secret half in the keyring.
pub fn delete(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    key: &PgpKey,
    with_secret: WithSecret,
) -> Result<(), PgpError> {
    if key.secret == SecretHeld::Held {
        if with_secret == WithSecret::Refuse {
            return Err(PgpError::SecretWouldBeLost(key.fingerprint));
        }
        crate::runtime::pgp::forget_secret_key(secrets, account_of(store, key), key.fingerprint)?;
    }
    store.delete_pgp_key(key.fingerprint)?;
    epoch_changed();
    Ok(())
}

/// Put back a public key [`delete`] forgot, as it was: its trust and where it came from kept. The
/// undo of deleting a key with no secret half; a secret half, once forgotten, is gone.
pub fn restore(store: &SqliteStore, key: &PgpKey) -> Result<(), PgpError> {
    store.put_pgp_key(PgpKey {
        secret: SecretHeld::Absent,
        ..key.clone()
    })?;
    epoch_changed();
    Ok(())
}

/// Mark a key as verified by the user.
pub fn verify(store: &SqliteStore, fingerprint: Fingerprint) -> Result<(), PgpError> {
    store.set_pgp_trust(fingerprint, KeyTrust::Verified)?;
    epoch_changed();
    Ok(())
}

/// The account a key's secret was kept for: that of an identity with an address on it.
///
/// Only a label — the keyring entry is named by the fingerprint alone — so a key that is no
/// identity's any more still finds its secret under the nil id.
fn account_of(store: &SqliteStore, key: &PgpKey) -> AccountId {
    key.emails
        .iter()
        .find_map(|email| identity_for(store, email))
        .map_or(account_id_from_uuid(uuid::Uuid::nil()), |i| i.account)
}

/// The secret key to sign with or decrypt by, with its passphrase when it has one.
///
/// `ask` is asked only for a protected key, and only once.
pub(crate) fn unlocking(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    key: &PgpKey,
    ask: Ask<'_>,
) -> Result<openpgp::Unlocking, PgpError> {
    let secret = crate::runtime::pgp::secret_key(secrets, account_of(store, key), key.fingerprint)?;
    let passphrase = if secret.is_locked() {
        // a passphrase that was not given is the empty one, which the key then refuses
        ask(key.fingerprint).unwrap_or_default()
    } else {
        String::new()
    };
    Ok(openpgp::Unlocking::new(secret, passphrase))
}

/// `fingerprint` in groups of four, as people compare them aloud.
pub fn grouped(fingerprint: Fingerprint) -> String {
    let hex = fingerprint.to_string();
    hex.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}
