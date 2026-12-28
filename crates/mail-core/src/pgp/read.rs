//! Reading: a message's signature checked and its encryption opened, when the reader opens it.
//!
//! Never at sync time: a sync stores the message as it arrived, and the search index holds what
//! a sync can read — for an encrypted message, nothing of its content. Decrypted content lives
//! in memory only: returned to the caller, and kept in a small cache in this process so opening
//! the same message again neither decrypts again nor asks for a passphrase again. It is never
//! written to the store, the blob directory or the index.

use mail_logic::protection::pgp::Protected;

use super::keys::unlocking;
use super::{PgpError, epoch};
use crate::Logged;
use crate::runtime::crypto::{instant, to_domain};
use crate::runtime::reading;
use email_crypto::openpgp::{self, KeyId, Keys, PublicKey};
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::protection::Ask;
use mail_parser::MessageRef;
use mail_store::key::pgp;
use mail_store::{Reads, Store, StoreError};
use std::sync::Mutex;

/// How many opened messages to keep in memory.
const CACHE_SIZE: usize = 32;

/// Opened messages, newest last, with the key epoch they were opened under. Only results worth
/// keeping are here: a message that could not be opened is asked about again next time, when the
/// user may have given a passphrase or imported a key.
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

/// Open `message` for reading: `Ok(None)` when it carries no OpenPGP, or its body is not here yet.
///
/// Decrypts with the user's secret keys the message is encrypted to, asking `ask` for a
/// passphrase only if one of those is protected, and checks the signature against every key the
/// store holds for its issuer. Gossip found inside is recorded for the message's recipients.
pub async fn open_message(
    store: &Store,
    secrets: &mail_auth::Vault,
    message: &Message,
    ask: Ask<'_>,
    now: Timestamp,
) -> Result<Option<Protected>, PgpError> {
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
        opened(&mut read, secrets, &raw, ask, now).await?
    };
    let Some((protected, gossip)) = found else {
        return Ok(None);
    };
    if !gossip.is_empty() {
        let recipients: Vec<String> = message
            .to
            .iter()
            .chain(&message.cc)
            .map(|a| a.email.to_string())
            .collect();
        // What gossip teaches is a convenience; failing to record it is no reason not to show
        // the message.
        crate::runtime::pgp::learn_gossip(store, &gossip, &recipients, Some(message.date), now)
            .await
            .or_log("recording the keys the message's gossip taught");
    }
    if matches!(
        protected.encryption,
        Encryption::Decrypted | Encryption::NotEncrypted
    ) {
        keep(raw_id, &protected);
    }
    Ok(Some(protected))
}

/// Whether `raw` is encrypted with OpenPGP where [`open_message`] would open it: PGP/MIME, or
/// an armored message for a plain body. No key is used and nothing is decrypted.
pub(crate) fn encrypted(raw: &[u8], now: Timestamp) -> bool {
    let Some(parsed) = reading::parse(raw) else {
        return false;
    };
    let keys = Keys::new(Vec::new(), Vec::new(), instant(now));
    // A message `email_crypto` refuses is never decrypted, so nothing of it can be quoted.
    openpgp::open(parsed.root(), &keys, &reading::crypto())
        .or_log("a message's OpenPGP could not be read")
        .flatten()
        .is_some_and(|opened| !matches!(opened.encryption, openpgp::Encryption::NotEncrypted))
}

/// The same, on bytes the caller already holds. Nothing is cached and no gossip is recorded.
pub async fn open_bytes(
    store: &Store,
    secrets: &mail_auth::Vault,
    raw: &[u8],
    ask: Ask<'_>,
    now: Timestamp,
) -> Result<Option<Protected>, PgpError> {
    let mut read = store.read().await?;
    Ok(opened(&mut read, secrets, raw, ask, now)
        .await?
        .map(|(protected, _)| protected))
}

/// The message opened, and the gossip found inside it. The message is parsed once, and the parse
/// is what the recipients are read from and what is opened.
///
/// A message the parser finds no message in, or that `email_crypto` refuses (past a limit, or
/// with a structure that could be read two ways), is shown as one with no OpenPGP in it, after
/// saying why in the log.
async fn opened(
    reads: &mut impl Reads,
    secrets: &mail_auth::Vault,
    raw: &[u8],
    ask: Ask<'_>,
    now: Timestamp,
) -> Result<Option<(Protected, Vec<openpgp::autocrypt::Header>)>, PgpError> {
    let Some(parsed) = reading::parse(raw) else {
        return Ok(None);
    };
    let message = parsed.root();
    let limits = reading::crypto();
    let secrets_for = secrets_for(reads, secrets, message, ask).await?;
    let mut keys = Keys::new(Vec::new(), secrets_for, instant(now));
    let Some(mut opened) = openpgp::open(message, &keys, &limits)
        .or_log("a message's OpenPGP could not be read")
        .flatten()
    else {
        return Ok(None);
    };
    // The signer is only known once the message is open, so the certificates are fetched then:
    // by the issuer's key id, from the store, and the message checked again against them.
    if let openpgp::Verification::UnknownKey { issuer, .. } = &opened.verification {
        let certs = certs_for(reads, *issuer).await?;
        if !certs.is_empty() {
            keys.public = certs;
            if let Some(again) = openpgp::open(message, &keys, &limits)
                .or_log("a message's OpenPGP could not be read again with its signer's keys")
                .flatten()
            {
                opened = again;
            }
        }
    }
    // A revocation by the signer's designated revoker is checked with the revoker's key, which
    // the message does not name; when one is waiting, the message is checked again with every
    // key held, so a revoker the user has is used. Rare, so the whole keyring is fine.
    if let openpgp::Verification::Good { key_now, .. } = &opened.verification
        && key_now.revocation_unverified
    {
        let issuer_certs = std::mem::take(&mut keys.public);
        keys.public = every_cert(reads).await?;
        keys.public.extend(issuer_certs);
        if let Some(again) = openpgp::open(message, &keys, &limits)
            .or_log("a message's OpenPGP could not be read again with the keys held")
            .flatten()
        {
            opened = again;
        }
    }
    let signer = match &opened.verification {
        openpgp::Verification::Good { signer, .. }
        | openpgp::Verification::Invalid { signer, .. } => pgp::get(reads, *signer).await?,
        _ => None,
    };
    let readable = matches!(
        opened.encryption,
        openpgp::Encryption::Decrypted | openpgp::Encryption::NotEncrypted
    );
    let shown = if readable {
        // a message that does not parse is shown as not readable
        mail_domain::mime::parse(&opened.message).ok()
    } else {
        None
    };
    Ok(Some((
        Protected {
            encryption: to_domain::encryption(opened.encryption),
            // The user's trust in the signer is what the store holds for that key.
            verification: to_domain::verification(
                opened.verification,
                signer
                    .as_ref()
                    .map_or(KeyTrust::Unverified, |key| key.trust),
            ),
            signer,
            raw: shown.is_some().then_some(opened.message),
            shown,
        },
        opened.gossip,
    )))
}

/// The user's secret keys that `message` is encrypted to, unlocked as far as `ask` allows.
async fn secrets_for(
    reads: &mut impl Reads,
    secrets: &mail_auth::Vault,
    message: MessageRef<'_>,
    ask: Ask<'_>,
) -> Result<Vec<openpgp::Unlocking>, PgpError> {
    let Some(to) = openpgp::recipients(message, &reading::crypto())
        .or_log("the keys a message is encrypted to could not be read")
        .flatten()
    else {
        return Ok(Vec::new());
    };
    let mut named = Vec::with_capacity(to.len());
    for id in &to {
        named.extend(pgp::for_key_id(reads, *id).await?);
    }
    // A message to an anonymous recipient names no key; every key of the user's is a candidate.
    let every = if to.iter().any(KeyId::is_wildcard) {
        pgp::list(reads).await?
    } else {
        Vec::new()
    };
    let held = held_once(named.into_iter().chain(every));
    let mut unlocked = Vec::with_capacity(held.len());
    for key in &held {
        unlocked.push(unlocking(reads, secrets, key, ask).await?);
    }
    Ok(unlocked)
}

/// The keys of `keys` whose secret half is held, each once.
fn held_once(keys: impl IntoIterator<Item = PgpKey>) -> Vec<PgpKey> {
    let mut seen = std::collections::HashSet::new();
    keys.into_iter()
        .filter(|key| key.secret == SecretHeld::Held && seen.insert(key.fingerprint.to_string()))
        .collect()
}

/// Every public key held.
async fn every_cert(reads: &mut impl Reads) -> Result<Vec<PublicKey>, PgpError> {
    Ok(pgp::list(reads)
        .await?
        .into_iter()
        // a key that does not parse revokes nothing
        .filter_map(|key| PublicKey::from_bytes(&key.key, &reading::crypto()).ok())
        .collect())
}

async fn certs_for(reads: &mut impl Reads, issuer: KeyId) -> Result<Vec<PublicKey>, PgpError> {
    Ok(pgp::for_key_id(reads, issuer)
        .await?
        .into_iter()
        // a key that does not parse cannot have signed anything
        .filter_map(|key| PublicKey::from_bytes(&key.key, &reading::crypto()).ok())
        .collect())
}
