//! S/MIME's effects: private keys in and out of the OS keyring, the operating system's trust
//! anchors, and correspondents' certificates learnt from their signed mail.
//!
//! The cryptography is `email_crypto::smime`'s and is pure. What happens here is what it cannot do:
//! read and write the keyring, read the system's certificate bundle, and write to the store what
//! arriving mail taught. Nothing here decrypts anything — mail is decrypted when the reader opens
//! it, never as it arrives.

use crate::runtime::RuntimeError;
use crate::runtime::crypto::{instant, to_domain};
use crate::runtime::error::Logged;
use crate::runtime::reading;
use email_crypto::smime::{self, Certificate, Keys, PrivateKey};
use jiff::Timestamp;
use mail_auth::Vault;
use mail_auth::{KeyKind, UnusableCredential};
use mail_domain::AccountId;
use mail_domain::CertSource;
use mail_domain::signing::{SigningKeyId, SigningKeyRef, SigningSecret};
use mail_parser::MessageRef;
use mail_store::Store;
use std::sync::OnceLock;

fn entry(account: AccountId, fingerprint: smime::Fingerprint) -> SigningKeyRef {
    SigningKeyRef {
        account,
        key: SigningKeyId::Smime(fingerprint),
    }
}

/// The private key of the certificate with `fingerprint`, from the keyring.
pub async fn private_key(
    secrets: &Vault,
    account: AccountId,
    fingerprint: smime::Fingerprint,
) -> Result<PrivateKey, RuntimeError> {
    match secrets.signing_key(&entry(account, fingerprint)).await? {
        SigningSecret::SmimeKey(pem) => {
            let pem = zeroize::Zeroizing::new(pem);
            Ok(PrivateKey::from_pkcs8_pem(&pem, &reading::crypto())?)
        }
        SigningSecret::OpenPgp(_) | SigningSecret::Relay(_) => {
            Err(UnusableCredential::HoldsSomethingElse {
                kind: KeyKind::Smime,
                fingerprint: fingerprint.to_string(),
            }
            .into())
        }
    }
}

/// Keep the private key of the certificate with `fingerprint` in the keyring.
pub async fn keep_private_key(
    secrets: &Vault,
    account: AccountId,
    fingerprint: smime::Fingerprint,
    key: &PrivateKey,
) -> Result<(), RuntimeError> {
    let pem = key.to_pkcs8_pem()?;
    Ok(secrets
        .set_signing_key(
            &entry(account, fingerprint),
            &SigningSecret::SmimeKey(pem.as_str().to_owned()),
        )
        .await?)
}

/// Remove the private key of `fingerprint` from the keyring. Already gone is success.
pub async fn forget_private_key(
    secrets: &Vault,
    account: AccountId,
    fingerprint: smime::Fingerprint,
) -> Result<(), RuntimeError> {
    Ok(secrets
        .delete_signing_key(&entry(account, fingerprint))
        .await?)
}

/// The operating system's certificate authorities, read once per process.
///
/// What `rustls-native-certs` finds: on Linux the bundle OpenSSL would read (or the one
/// `SSL_CERT_FILE` names), the system store on macOS and Windows. The bundle does not say which
/// authorities are trusted for mail as opposed to web servers, so every one is taken as an
/// anchor for both. A certificate that cannot be parsed is skipped; a machine with no bundle has
/// no system anchors, and only certificates the user trusts are believed.
pub fn system_anchors() -> &'static [Certificate] {
    static ANCHORS: OnceLock<Vec<Certificate>> = OnceLock::new();
    ANCHORS.get_or_init(|| {
        mail_net::roots::system()
            .iter()
            // a system root that is not a certificate is not an anchor
            .filter_map(|der| Certificate::from_der(der.as_ref(), &reading::crypto()).ok())
            .collect()
    })
}

/// The certificate a signed message from `from` was signed with, as a row to keep, when its
/// signature holds and the certificate names `from`; `arrived` is when it was seen.
///
/// Whether the certificate is to be believed is not decided here — that is asked each time it
/// is used, against the trust anchors of that moment — but a certificate is kept for an address
/// only when mail from that address proved it holds the key. Reads only what arrives in the
/// clear: a signature inside an encrypted message is learnt when the reader opens it. Pure: it
/// reads the message the caller parsed and writes nothing.
pub fn signer_of(
    message: MessageRef<'_>,
    from: &str,
    arrived: Timestamp,
) -> Option<mail_domain::SmimeCert> {
    let keys = Keys::new(&[], &[], &[], instant(arrived));
    let opened = smime::open(message, &keys, &reading::crypto())
        .or_log("a message's S/MIME signature could not be read")??;
    proven_signer(&opened, from, arrived)
}

/// Keep what an opened message's signature taught, under the rule [`signer_of`] states.
pub async fn keep_signer(
    store: &Store,
    opened: &smime::Opened,
    from: &str,
    seen: Timestamp,
) -> Result<(), RuntimeError> {
    let Some(cert) = proven_signer(opened, from, seen) else {
        return Ok(());
    };
    let fingerprint = cert.fingerprint;
    let mut write = store.write().await?;
    let before = mail_store::key::smime::get(&mut write, fingerprint).await?;
    let after = mail_store::key::smime::put(&mut write, cert).await?;
    write.commit().await?;
    if before.is_none_or(|b| b.chain != after.chain || b.emails != after.emails) {
        crate::runtime::epoch::keys_changed();
    }
    Ok(())
}

/// The signer's certificate as a row, when the signature holds and the certificate is for `from`.
fn proven_signer(
    opened: &smime::Opened,
    from: &str,
    seen: Timestamp,
) -> Option<mail_domain::SmimeCert> {
    let proved = match &opened.verification {
        smime::Verification::Good { .. } => true,
        smime::Verification::InvalidCertificate { problems, .. } => !problems
            .iter()
            .any(|p| matches!(p, smime::CertificateProblem::NotFrom { .. })),
        _ => false,
    };
    let signer = opened.signer.as_ref()?;
    (proved && signer.cert.is_for(from))
        .then(|| to_domain::smime_cert(&signer.cert, &signer.chain, CertSource::Received, seen))
}
