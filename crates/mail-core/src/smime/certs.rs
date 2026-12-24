//! Certificate management: import an identity or a certificate, export one, trust one, forget
//! one — and find the certificate to use for an address.
//!
//! Certificates go to the store, private keys to the OS keyring through `crate::runtime::smime`.
//! Nothing here writes a private key anywhere else; the PKCS#12 file's password is used to open
//! it and kept nowhere.

use super::{SmimeError, epoch_changed};
use crate::pgp::keys::first_identity;
use crate::runtime::crypto::to_domain;
use crate::runtime::reading;
use email_crypto::smime::{self, Certificate, Identity};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::protection::WithSecret;
use mail_store::key::smime as certs;
use mail_store::{Reads, Store, StoreError, Write};

/// The user's own current certificate for `address`: one whose private key the keyring holds and
/// that is valid at `now`, best first.
pub async fn own_cert(
    store: &Store,
    address: &str,
    now: Timestamp,
) -> Result<Option<SmimeCert>, SmimeError> {
    Ok(own_cert_of(&mut store.read().await?, address, now).await?)
}

/// [`own_cert`], read in the transaction the caller holds.
pub(crate) async fn own_cert_of(
    reads: &mut impl Reads,
    address: &str,
    now: Timestamp,
) -> Result<Option<SmimeCert>, StoreError> {
    Ok(certs::for_address(reads, address)
        .await?
        .into_iter()
        .find(|c| c.secret == SecretHeld::Held && c.current_at(now)))
}

/// The certificate to encrypt to for `address` at `now`: the best of its certificates that is
/// current and that mail can be encrypted to.
pub async fn cert_for(
    reads: &mut impl Reads,
    address: &str,
    now: Timestamp,
) -> Result<Option<(SmimeCert, Certificate)>, SmimeError> {
    Ok(certs::for_address(reads, address)
        .await?
        .into_iter()
        .find_map(|record| {
            // A kept certificate that no longer parses is none to encrypt to: the next is tried.
            let cert = Certificate::from_der(&record.der, &reading::crypto()).ok()?;
            (record.current_at(now) && cert.can_encrypt()).then_some((record, cert))
        }))
}

/// What importing a file kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub cert: SmimeCert,
}

/// Import `bytes`: certificates (PEM or DER), kept as [`CertSource::Imported`]; or else a
/// PKCS#12 identity, opened with the password `password` gives, its certificate kept as the
/// user's own and its private key put in the keyring.
///
/// An identity whose certificate names none of the user's addresses is refused rather than
/// kept: there is no identity it could sign for.
pub async fn import(
    store: &Store,
    secrets: &mail_auth::Vault,
    bytes: &[u8],
    password: &(dyn Fn() -> Option<String> + Sync),
    now: Timestamp,
) -> Result<Vec<Imported>, SmimeError> {
    let mut write = store.write().await?;
    let read = smime::read_certs(bytes, &reading::crypto())
        // Bytes that are no certificates may be a PKCS#12 identity, tried below.
        .ok()
        .filter(|certs| !certs.is_empty());
    let imported = match read {
        Some(read) => {
            let mut imported = Vec::with_capacity(read.len());
            for cert in &read {
                let record = to_domain::smime_cert(cert, &[], CertSource::Imported, now);
                imported.push(Imported {
                    cert: certs::put(&mut write, record).await?,
                });
            }
            imported
        }
        None => {
            let password = zeroize::Zeroizing::new(password().ok_or(SmimeError::NoPassword)?);
            let identity =
                smime::Identity::from_pkcs12(bytes, password.as_str(), &reading::crypto())?;
            vec![import_identity(&mut write, secrets, &identity, now).await?]
        }
    };
    write.commit().await?;
    epoch_changed();
    Ok(imported)
}

/// Keep `identity`: its private key in the keyring, its certificate and chain in the store.
pub async fn import_identity(
    write: &mut Write,
    secrets: &mail_auth::Vault,
    identity: &Identity,
    now: Timestamp,
) -> Result<Imported, SmimeError> {
    let emails = identity.cert().emails();
    let owner = first_identity(write, &emails)
        .await
        .ok_or_else(|| SmimeError::NotYours {
            fingerprint: identity.cert().fingerprint(),
            addresses: emails.clone(),
        })?;
    let fingerprint = identity.cert().fingerprint();
    crate::runtime::smime::keep_private_key(secrets, owner.account, fingerprint, identity.key())
        .await?;
    let mut record =
        to_domain::smime_cert(identity.cert(), identity.chain(), CertSource::Identity, now);
    record.secret = SecretHeld::Held;
    let kept = certs::put(write, record).await?;
    // The issuers are certificates too, and a later message signed under them needs them to
    // build its chain even when it does not carry them.
    for issuer in identity.chain() {
        certs::put(
            write,
            to_domain::smime_cert(issuer, &[], CertSource::Imported, now),
        )
        .await?;
    }
    Ok(Imported { cert: kept })
}

/// Every certificate kept, the person's own and others'.
pub async fn list(store: &Store) -> Result<Vec<SmimeCert>, SmimeError> {
    let mut read = store.read().await?;
    Ok(certs::list(&mut read).await?)
}

/// A certificate named by its fingerprint, or by an address it is for.
pub async fn find(store: &Store, named: &str) -> Result<SmimeCert, SmimeError> {
    let mut read = store.read().await?;
    if let Ok(fingerprint) = parse_cert_fingerprint(named) {
        return certs::get(&mut read, fingerprint)
            .await?
            .ok_or_else(|| SmimeError::NoCert(named.to_owned()));
    }
    certs::for_address(&mut read, named)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| SmimeError::NoCert(named.to_owned()))
}

/// The certificate, PEM.
pub fn export(cert: &SmimeCert) -> Result<String, SmimeError> {
    Ok(Certificate::from_der(&cert.der, &reading::crypto())?.to_pem()?)
}

/// Trust a certificate as an anchor of the user's own, or take that back.
pub async fn trust(
    store: &Store,
    fingerprint: smime::Fingerprint,
    trust: KeyTrust,
) -> Result<(), SmimeError> {
    let mut write = store.write().await?;
    certs::set_trust(&mut write, fingerprint, trust).await?;
    write.commit().await?;
    epoch_changed();
    Ok(())
}

/// Forget a certificate: its row, and — when confirmed — its private key in the keyring.
pub async fn delete(
    store: &Store,
    secrets: &mail_auth::Vault,
    cert: &SmimeCert,
    with_secret: WithSecret,
) -> Result<(), SmimeError> {
    let mut write = store.write().await?;
    if cert.secret == SecretHeld::Held {
        if with_secret == WithSecret::Refuse {
            return Err(SmimeError::SecretWouldBeLost(cert.fingerprint));
        }
        let account = account_of(&mut write, cert).await;
        crate::runtime::smime::forget_private_key(secrets, account, cert.fingerprint).await?;
    }
    certs::remove(&mut write, cert.fingerprint).await?;
    write.commit().await?;
    epoch_changed();
    Ok(())
}

/// Put back a certificate [`delete`] forgot, as it was: its trust and where it came from kept.
/// The undo of deleting one with no private key; a private key, once forgotten, is gone.
pub async fn restore(store: &Store, cert: &SmimeCert) -> Result<(), SmimeError> {
    let mut write = store.write().await?;
    certs::put(
        &mut write,
        SmimeCert {
            secret: SecretHeld::Absent,
            ..cert.clone()
        },
    )
    .await?;
    write.commit().await?;
    epoch_changed();
    Ok(())
}

/// The account a private key was kept for: that of an identity with an address on the
/// certificate. Only a label — the keyring entry is named by the fingerprint alone.
async fn account_of(reads: &mut impl Reads, cert: &SmimeCert) -> AccountId {
    first_identity(reads, &cert.emails)
        .await
        .map_or(account_id_from_uuid(uuid::Uuid::nil()), |i| i.account)
}

/// The user's identity for `record`: its private key from the keyring, its certificate and its
/// chain.
pub(crate) async fn identity_of(
    reads: &mut impl Reads,
    secrets: &mail_auth::Vault,
    record: &SmimeCert,
) -> Result<Identity, SmimeError> {
    let account = account_of(reads, record).await;
    let key = crate::runtime::smime::private_key(secrets, account, record.fingerprint).await?;
    let cert = Certificate::from_der(&record.der, &reading::crypto())?;
    let chain = record
        .chain
        .iter()
        // a certificate that does not parse is left out of the chain
        .filter_map(|der| Certificate::from_der(der, &reading::crypto()).ok())
        .collect();
    Ok(Identity::new(key, cert, chain)?)
}
