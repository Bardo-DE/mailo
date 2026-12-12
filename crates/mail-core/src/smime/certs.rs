//! Certificate management: import an identity or a certificate, export one, trust one, forget
//! one — and find the certificate to use for an address.
//!
//! Certificates go to the store, private keys to the OS keyring through `crate::runtime::smime`.
//! Nothing here writes a private key anywhere else; the PKCS#12 file's password is used to open
//! it and kept nowhere.

use super::{SmimeError, epoch_changed};
use crate::pgp::keys::identity_for;
use crate::runtime::crypto::to_domain;
use crate::runtime::reading;
use email_crypto::smime::{self, Certificate, Identity};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::protection::WithSecret;
use mail_store::{SqliteStore, Store};

/// The user's own current certificate for `address`: one whose private key the keyring holds and
/// that is valid at `now`, best first.
pub fn own_cert(
    store: &SqliteStore,
    address: &str,
    now: Timestamp,
) -> Result<Option<SmimeCert>, SmimeError> {
    Ok(store
        .smime_certs_for(address)?
        .into_iter()
        .find(|c| c.secret == SecretHeld::Held && c.current_at(now)))
}

/// The certificate to encrypt to for `address` at `now`: the best of its certificates that is
/// current and that mail can be encrypted to.
pub fn cert_for(
    store: &SqliteStore,
    address: &str,
    now: Timestamp,
) -> Result<Option<(SmimeCert, Certificate)>, SmimeError> {
    for record in store.smime_certs_for(address)? {
        let Ok(cert) = Certificate::from_der(&record.der, &reading::crypto()) else {
            continue;
        };
        if record.current_at(now) && cert.can_encrypt() {
            return Ok(Some((record, cert)));
        }
    }
    Ok(None)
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
pub fn import(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    bytes: &[u8],
    password: &dyn Fn() -> Option<String>,
    now: Timestamp,
) -> Result<Vec<Imported>, SmimeError> {
    if let Ok(certs) = smime::read_certs(bytes, &reading::crypto())
        && !certs.is_empty()
    {
        let mut out = Vec::new();
        for cert in &certs {
            let kept = store.put_smime_cert(to_domain::smime_cert(
                cert,
                &[],
                CertSource::Imported,
                now,
            ))?;
            out.push(Imported { cert: kept });
        }
        epoch_changed();
        return Ok(out);
    }
    let password = zeroize::Zeroizing::new(password().ok_or(SmimeError::NoPassword)?);
    let identity = smime::Identity::from_pkcs12(bytes, password.as_str(), &reading::crypto())?;
    Ok(vec![import_identity(store, secrets, &identity, now)?])
}

/// Keep `identity`: its private key in the keyring, its certificate and chain in the store.
pub fn import_identity(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    identity: &Identity,
    now: Timestamp,
) -> Result<Imported, SmimeError> {
    let emails = identity.cert().emails();
    let owner = emails
        .iter()
        .find_map(|email| identity_for(store, email))
        .ok_or_else(|| SmimeError::NotYours {
            fingerprint: identity.cert().fingerprint(),
            addresses: emails.clone(),
        })?;
    let fingerprint = identity.cert().fingerprint();
    crate::runtime::smime::keep_private_key(secrets, owner.account, fingerprint, identity.key())?;
    let mut record =
        to_domain::smime_cert(identity.cert(), identity.chain(), CertSource::Identity, now);
    record.secret = SecretHeld::Held;
    let kept = store.put_smime_cert(record)?;
    // The issuers are certificates too, and a later message signed under them needs them to
    // build its chain even when it does not carry them.
    for issuer in identity.chain() {
        store.put_smime_cert(to_domain::smime_cert(
            issuer,
            &[],
            CertSource::Imported,
            now,
        ))?;
    }
    epoch_changed();
    Ok(Imported { cert: kept })
}

/// A certificate named by its fingerprint, or by an address it is for.
pub fn find(store: &SqliteStore, named: &str) -> Result<SmimeCert, SmimeError> {
    if let Ok(fingerprint) = parse_cert_fingerprint(named) {
        return store
            .smime_cert(fingerprint)?
            .ok_or_else(|| SmimeError::NoCert(named.to_owned()));
    }
    store
        .smime_certs_for(named)?
        .into_iter()
        .next()
        .ok_or_else(|| SmimeError::NoCert(named.to_owned()))
}

/// The certificate, PEM.
pub fn export(cert: &SmimeCert) -> Result<String, SmimeError> {
    Ok(Certificate::from_der(&cert.der, &reading::crypto())?.to_pem()?)
}

/// Trust a certificate as an anchor of the user's own, or take that back.
pub fn trust(
    store: &SqliteStore,
    fingerprint: smime::Fingerprint,
    trust: KeyTrust,
) -> Result<(), SmimeError> {
    store.set_smime_trust(fingerprint, trust)?;
    epoch_changed();
    Ok(())
}

/// Forget a certificate: its row, and — when confirmed — its private key in the keyring.
pub fn delete(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    cert: &SmimeCert,
    with_secret: WithSecret,
) -> Result<(), SmimeError> {
    if cert.secret == SecretHeld::Held {
        if with_secret == WithSecret::Refuse {
            return Err(SmimeError::SecretWouldBeLost(cert.fingerprint));
        }
        crate::runtime::smime::forget_private_key(
            secrets,
            account_of(store, cert),
            cert.fingerprint,
        )?;
    }
    store.delete_smime_cert(cert.fingerprint)?;
    epoch_changed();
    Ok(())
}

/// Put back a certificate [`delete`] forgot, as it was: its trust and where it came from kept.
/// The undo of deleting one with no private key; a private key, once forgotten, is gone.
pub fn restore(store: &SqliteStore, cert: &SmimeCert) -> Result<(), SmimeError> {
    store.put_smime_cert(SmimeCert {
        secret: SecretHeld::Absent,
        ..cert.clone()
    })?;
    epoch_changed();
    Ok(())
}

/// The account a private key was kept for: that of an identity with an address on the
/// certificate. Only a label — the keyring entry is named by the fingerprint alone.
fn account_of(store: &SqliteStore, cert: &SmimeCert) -> AccountId {
    cert.emails
        .iter()
        .find_map(|email| identity_for(store, email))
        .map_or(account_id_from_uuid(uuid::Uuid::nil()), |i| i.account)
}

/// The user's identity for `record`: its private key from the keyring, its certificate and its
/// chain.
pub(crate) fn identity_of(
    store: &SqliteStore,
    secrets: &crate::secrets::Vault,
    record: &SmimeCert,
) -> Result<Identity, SmimeError> {
    let key =
        crate::runtime::smime::private_key(secrets, account_of(store, record), record.fingerprint)?;
    let cert = Certificate::from_der(&record.der, &reading::crypto())?;
    let chain = record
        .chain
        .iter()
        // a certificate that does not parse is left out of the chain
        .filter_map(|der| Certificate::from_der(der, &reading::crypto()).ok())
        .collect();
    Ok(Identity::new(key, cert, chain)?)
}
