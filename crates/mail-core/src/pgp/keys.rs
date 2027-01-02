//! Key management: make a key for an identity, import and export keys, forget one, mark one
//! verified or take that back — and find the key to use for an address.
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
use mail_store::key::pgp;
use mail_store::{Reads, Store, StoreError, Write};

/// An identity of the user's, found by its address on any account.
pub(crate) async fn identity_for(reads: &mut impl Reads, address: &str) -> Option<Identity> {
    mail_store::account::identity_for_address(reads, address)
        .await
        .or_log("an identity could not be looked up by its address")
        .flatten()
}

/// The user's own key for `address`: one whose secret half the keyring holds, best first.
pub async fn own_key(store: &Store, address: &str) -> Result<Option<PgpKey>, PgpError> {
    Ok(own_key_of(&mut store.read().await?, address).await?)
}

/// [`own_key`], read in the transaction the caller holds.
pub(crate) async fn own_key_of(
    reads: &mut impl Reads,
    address: &str,
) -> Result<Option<PgpKey>, StoreError> {
    Ok(pgp::for_address(reads, address)
        .await?
        .into_iter()
        .find(|k| k.secret == SecretHeld::Held))
}

/// The key to encrypt to for `address` at `now`: the best of its keys that can be encrypted to.
pub async fn key_for(
    reads: &mut impl Reads,
    address: &str,
    now: Timestamp,
) -> Result<Option<(PgpKey, PublicKey)>, PgpError> {
    for key in pgp::for_address(reads, address).await? {
        let Ok(cert) = PublicKey::from_bytes(&key.key, &reading::crypto()) else {
            continue;
        };
        let cert = with_revokers(reads, cert).await?;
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
pub(crate) async fn with_revokers(
    reads: &mut impl Reads,
    cert: PublicKey,
) -> Result<PublicKey, PgpError> {
    if !cert.revocation_unverified() {
        return Ok(cert);
    }
    let held: Vec<PublicKey> = pgp::list(reads)
        .await?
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
pub async fn generate(
    store: &Store,
    secrets: &mail_auth::Vault,
    address: &str,
    now: Timestamp,
) -> Result<PgpKey, PgpError> {
    let identity = {
        let mut read = store.read().await?;
        let identity = identity_for(&mut read, address)
            .await
            .ok_or_else(|| PgpError::NoIdentity(address.to_owned()))?;
        if let Some(held) = own_key_of(&mut read, &identity.from.email).await? {
            return Err(PgpError::AlreadyHasKey {
                address: identity.from.email.to_string(),
                fingerprint: held.fingerprint,
            });
        }
        identity
    };
    let user_id = identity.from.user_id();
    let secret = openpgp::generate(&user_id, instant(now), &mut rand::rngs::OsRng)?;
    crate::runtime::pgp::keep_secret_key(secrets, identity.account, &secret).await?;
    let mut record = to_domain::pgp_key(
        &secret.public(),
        KeySource::Generated,
        now,
        &[identity.from.email.as_str()],
    )?;
    record.secret = SecretHeld::Held;
    let mut write = store.write().await?;
    let kept = pgp::put(&mut write, record).await?;
    write.commit().await?;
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
pub async fn import(
    store: &Store,
    secrets: &mail_auth::Vault,
    bytes: &[u8],
    now: Timestamp,
) -> Result<Vec<Imported>, PgpError> {
    let mut write = store.write().await?;
    let mut out = Vec::new();
    for key in openpgp::read_keys(bytes, &reading::crypto())? {
        match key {
            Transferable::Public(cert) => {
                let kept = pgp::put(
                    &mut write,
                    to_domain::pgp_key(&cert, KeySource::Imported, now, &[])?,
                )
                .await?;
                out.push(Imported {
                    key: kept,
                    secret: None,
                });
            }
            Transferable::Secret(secret) => {
                out.push(import_secret(&mut write, secrets, &secret, now).await?);
            }
            // A kind of key this program does not know is not imported.
            _ => {}
        }
    }
    write.commit().await?;
    epoch_changed();
    Ok(out)
}

async fn import_secret(
    write: &mut Write,
    secrets: &mail_auth::Vault,
    secret: &SecretKey,
    now: Timestamp,
) -> Result<Imported, PgpError> {
    let public = secret.public();
    let emails = public.emails();
    let identity = first_identity(write, &emails)
        .await
        .ok_or_else(|| PgpError::NotYours {
            fingerprint: secret.fingerprint(),
            addresses: emails,
        })?;
    crate::runtime::pgp::keep_secret_key(secrets, identity.account, secret).await?;
    let mut record = to_domain::pgp_key(&public, KeySource::Imported, now, &[])?;
    record.secret = SecretHeld::Held;
    Ok(Imported {
        key: pgp::put(write, record).await?,
        secret: Some(if secret.is_locked() {
            Lock::Passphrase
        } else {
            Lock::Open
        }),
    })
}

/// The first identity of the user's with one of `emails` as its address.
pub(crate) async fn first_identity(reads: &mut impl Reads, emails: &[String]) -> Option<Identity> {
    for email in emails {
        if let Some(identity) = identity_for(reads, email).await {
            return Some(identity);
        }
    }
    None
}

/// Every key kept, the person's own and others'.
pub async fn list(store: &Store) -> Result<Vec<PgpKey>, PgpError> {
    let mut read = store.read().await?;
    Ok(pgp::list(&mut read).await?)
}

/// A key named by its fingerprint, or by an address it is for.
pub async fn find(store: &Store, named: &str) -> Result<PgpKey, PgpError> {
    let mut read = store.read().await?;
    if let Ok(fingerprint) = parse_fingerprint(named) {
        return pgp::get(&mut read, fingerprint)
            .await?
            .ok_or_else(|| PgpError::NoKey(named.to_owned()));
    }
    pgp::for_address(&mut read, named)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| PgpError::NoKey(named.to_owned()))
}

/// The public key, armored.
pub fn export_public(key: &PgpKey) -> Result<String, PgpError> {
    Ok(PublicKey::from_bytes(&key.key, &reading::crypto())?.to_armored_string()?)
}

/// The secret key, armored, from the keyring. Only for a key whose secret half is held.
pub async fn export_secret(
    store: &Store,
    secrets: &mail_auth::Vault,
    key: &PgpKey,
) -> Result<String, PgpError> {
    if key.secret != SecretHeld::Held {
        return Err(PgpError::NoSecret(key.fingerprint));
    }
    let account = account_of(&mut store.read().await?, key).await;
    let secret = crate::runtime::pgp::secret_key(secrets, account, key.fingerprint).await?;
    Ok(secret.to_armored_string()?.as_str().to_owned())
}

/// Forget a key: its row, and — when confirmed — its secret half in the keyring.
pub async fn delete(
    store: &Store,
    secrets: &mail_auth::Vault,
    key: &PgpKey,
    with_secret: WithSecret,
) -> Result<(), PgpError> {
    let mut write = store.write().await?;
    if key.secret == SecretHeld::Held {
        if with_secret == WithSecret::Refuse {
            return Err(PgpError::SecretWouldBeLost(key.fingerprint));
        }
        let account = account_of(&mut write, key).await;
        crate::runtime::pgp::forget_secret_key(secrets, account, key.fingerprint).await?;
    }
    pgp::remove(&mut write, key.fingerprint).await?;
    write.commit().await?;
    epoch_changed();
    Ok(())
}

/// Put back a public key [`delete`] forgot, as it was: its trust and where it came from kept. The
/// undo of deleting a key with no secret half; a secret half, once forgotten, is gone.
pub async fn restore(store: &Store, key: &PgpKey) -> Result<(), PgpError> {
    let mut write = store.write().await?;
    pgp::put(
        &mut write,
        PgpKey {
            secret: SecretHeld::Absent,
            ..key.clone()
        },
    )
    .await?;
    write.commit().await?;
    epoch_changed();
    Ok(())
}

/// Keep a public key a lookup found ([`super::find_address`]): not verified, and with no secret
/// half. A key already held keeps what is held of it.
pub async fn keep(store: &Store, found: PgpKey) -> Result<PgpKey, PgpError> {
    let mut write = store.write().await?;
    let kept = pgp::put(
        &mut write,
        PgpKey {
            trust: KeyTrust::Unverified,
            secret: SecretHeld::Absent,
            ..found
        },
    )
    .await?;
    write.commit().await?;
    epoch_changed();
    Ok(kept)
}

/// Mark a key as verified by the user, or take that back.
pub async fn set_trust(
    store: &Store,
    fingerprint: Fingerprint,
    trust: KeyTrust,
) -> Result<(), PgpError> {
    let mut write = store.write().await?;
    pgp::set_trust(&mut write, fingerprint, trust).await?;
    write.commit().await?;
    epoch_changed();
    Ok(())
}

/// The account a key's secret was kept for: that of an identity with an address on it.
///
/// Only a label — the keyring entry is named by the fingerprint alone — so a key that is no
/// identity's any more still finds its secret under the nil id.
async fn account_of(reads: &mut impl Reads, key: &PgpKey) -> AccountId {
    first_identity(reads, &key.emails)
        .await
        .map_or(account_id_from_uuid(uuid::Uuid::nil()), |i| i.account)
}

/// The secret key to sign with or decrypt by, with its passphrase when it has one.
///
/// `ask` is asked only for a protected key, and only once.
pub(crate) async fn unlocking(
    reads: &mut impl Reads,
    secrets: &mail_auth::Vault,
    key: &PgpKey,
    ask: Ask<'_>,
) -> Result<openpgp::Unlocking, PgpError> {
    let secret =
        crate::runtime::pgp::secret_key(secrets, account_of(reads, key).await, key.fingerprint)
            .await?;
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
