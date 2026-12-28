//! Reading: a message's S/MIME signature checked and its encryption opened, when the reader
//! opens it.
//!
//! As with OpenPGP (`crate::pgp::read`): never at sync time for encrypted mail, and decrypted
//! content lives in memory only — returned to the caller and kept in a small cache in this
//! process, never written to the store, the blob directory or the index. What a signature
//! teaches — the signer's certificate — is kept, under the rule `crate::runtime::smime` states.

use mail_logic::protection::smime::Protected;

use super::certs::identity_of;
use super::{SmimeError, epoch};
use crate::error::Logged;
use crate::runtime::crypto::{instant, to_domain};
use crate::runtime::reading;
use email_crypto::smime::{self, Certificate, Identity, Keys};
use jiff::Timestamp;
use mail_domain::*;
use mail_parser::MessageRef;
use mail_store::key::smime as certs;
use mail_store::{Reads, Store, StoreError};
use std::sync::Mutex;

/// How many opened messages to keep in memory.
const CACHE_SIZE: usize = 32;

/// Opened messages, newest last, with the certificate epoch they were opened under. Only those
/// that opened: one that could not be is asked about again, when an identity may have arrived.
static CACHE: Mutex<Vec<(BlobHash, u64, Protected)>> = Mutex::new(Vec::new());

fn cached(raw: BlobHash) -> Option<Protected> {
    let now = epoch();
    let cache = CACHE.lock().unwrap_or_else(|held| held.into_inner());
    cache
        .iter()
        .find(|(blob, at, _)| *blob == raw && *at == now)
        .map(|(_, _, protected)| protected.clone())
}

fn keep(raw: BlobHash, protected: &Protected) {
    let mut cache = CACHE.lock().unwrap_or_else(|held| held.into_inner());
    cache.retain(|(blob, _, _)| *blob != raw);
    cache.push((raw, epoch(), protected.clone()));
    if cache.len() > CACHE_SIZE {
        cache.remove(0);
    }
}

/// Open `message` for reading: `Ok(None)` when it carries no S/MIME, or its body is not here
/// yet.
///
/// Decrypts with the user's private keys for the certificates the message is encrypted to, and
/// checks the signature against the system's trust anchors and the certificates the user trusts.
/// The signer's certificate is kept for the sender's address when the signature proves it.
pub async fn open_message(
    store: &Store,
    secrets: &mail_auth::Vault,
    message: &Message,
    now: Timestamp,
) -> Result<Option<Protected>, SmimeError> {
    let Some(raw_id) = message.body.raw() else {
        return Ok(None);
    };
    if let Some(hit) = cached(raw_id) {
        return Ok(Some(hit));
    }
    let found = {
        let mut read = store.read().await?;
        let raw = mail_store::blob::get(&mut read, &raw_id)
            .await?
            .ok_or(StoreError::NotFound { what: "blob" })?;
        opened(&mut read, secrets, &raw, now).await?
    };
    let Some((protected, opened)) = found else {
        return Ok(None);
    };
    // What a signature teaches is a convenience; failing to record it is no reason not to show
    // the message.
    // With no sender there is no address to keep the signer's certificate for.
    if let Some(from) = &message.from {
        crate::runtime::smime::keep_signer(store, &opened, &from.email, now)
            .await
            .or_log("the signer's certificate was not kept");
    }
    if matches!(
        protected.encryption,
        SmimeEncryption::Decrypted
            | SmimeEncryption::DecryptedAuthenticated
            | SmimeEncryption::NotEncrypted
    ) {
        keep(raw_id, &protected);
    }
    Ok(Some(protected))
}

/// Whether `raw` is encrypted with S/MIME (enveloped or auth-enveloped data, not the
/// signed-data of an opaque signature). No key is used and nothing is decrypted.
pub(crate) fn encrypted(raw: &[u8], now: Timestamp) -> bool {
    let Some(parsed) = reading::parse(raw) else {
        return false;
    };
    let keys = Keys::new(&[], &[], &[], instant(now));
    // A message `email_crypto` refuses is never decrypted, so nothing of it can be quoted.
    smime::open(parsed.root(), &keys, &reading::crypto())
        .or_log("a message's S/MIME could not be read")
        .flatten()
        .is_some_and(|opened| !matches!(opened.encryption, smime::Encryption::NotEncrypted))
}

/// The same, on bytes the caller already holds. Nothing is cached and nothing is learnt.
pub async fn open_bytes(
    store: &Store,
    secrets: &mail_auth::Vault,
    raw: &[u8],
    now: Timestamp,
) -> Result<Option<Protected>, SmimeError> {
    let mut read = store.read().await?;
    Ok(opened(&mut read, secrets, raw, now)
        .await?
        .map(|(protected, _)| protected))
}

async fn opened(
    reads: &mut impl Reads,
    secrets: &mail_auth::Vault,
    raw: &[u8],
    now: Timestamp,
) -> Result<Option<(Protected, smime::Opened)>, SmimeError> {
    let Some(parsed) = reading::parse(raw) else {
        return Ok(None);
    };
    let message = parsed.root();
    let identities = identities_for(reads, secrets, message).await?;
    let held = certs::list(reads).await?;
    let mut certs: Vec<Certificate> = Vec::new();
    let mut anchors: Vec<Certificate> = crate::runtime::smime::system_anchors().to_vec();
    for record in &held {
        let Ok(cert) = Certificate::from_der(&record.der, &reading::crypto()) else {
            continue;
        };
        if record.trust == KeyTrust::Verified {
            anchors.push(cert.clone());
        }
        certs.push(cert);
        certs.extend(
            record
                .chain
                .iter()
                // a certificate that does not parse is left out of the chain
                .filter_map(|der| Certificate::from_der(der, &reading::crypto()).ok()),
        );
    }
    let keys = Keys::new(&identities, &certs, &anchors, instant(now));
    // A message `email_crypto` refuses (past a limit, or with a structure that could be read two
    // ways) is shown as one with no S/MIME in it, after saying why in the log.
    let Some(opened) = smime::open(message, &keys, &reading::crypto())
        .or_log("a message's S/MIME could not be read")
        .flatten()
    else {
        return Ok(None);
    };
    let signer = match &opened.signer {
        Some(signer) => Some(
            certs::get(reads, signer.cert.fingerprint())
                .await?
                .unwrap_or_else(|| {
                    to_domain::smime_cert(&signer.cert, &signer.chain, CertSource::Received, now)
                }),
        ),
        None => None,
    };
    let readable = matches!(
        opened.encryption,
        smime::Encryption::Decrypted
            | smime::Encryption::DecryptedAuthenticated
            | smime::Encryption::NotEncrypted
    );
    let shown = if readable {
        // a message that does not parse is shown as not readable
        mail_domain::mime::parse(&opened.message).ok()
    } else {
        None
    };
    Ok(Some((
        Protected {
            encryption: to_domain::smime_encryption(opened.encryption.clone()),
            verification: to_domain::smime_verification(opened.verification.clone()),
            signer,
            raw: shown.is_some().then(|| opened.message.clone()),
            shown,
        },
        opened,
    )))
}

/// The user's identities `message` is encrypted to, their private keys read from the keyring. Empty
/// for a message not encrypted, or not to the user; the keyring is not touched then.
async fn identities_for(
    reads: &mut impl Reads,
    secrets: &mail_auth::Vault,
    message: MessageRef<'_>,
) -> Result<Vec<Identity>, SmimeError> {
    let Some(to) = smime::recipients(message, &reading::crypto())
        .or_log("the certificates a message is encrypted to could not be read")
        .flatten()
    else {
        return Ok(Vec::new());
    };
    let addressed: Vec<SmimeCert> = certs::list(reads)
        .await?
        .into_iter()
        .filter(|record| record.secret == SecretHeld::Held)
        .filter(|record| {
            Certificate::from_der(&record.der, &reading::crypto())
                .is_ok_and(|cert| to.iter().any(|id| id.identifies(&cert)))
        })
        .collect();
    let mut identities = Vec::with_capacity(addressed.len());
    for record in &addressed {
        identities.push(identity_of(reads, secrets, record).await?);
    }
    Ok(identities)
}
