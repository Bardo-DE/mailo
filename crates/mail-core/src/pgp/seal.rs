//! Sending: an outgoing message made what its draft asks — signed, encrypted, both — and
//! carrying the sender's Autocrypt header.
//!
//! Done when the bytes are frozen, as Send is pressed (`compose::queue`), not when the outbox
//! later hands them to the server: that is when the user is there to be asked for a passphrase
//! or told that a recipient has no key, and the signature covers only the content, so the
//! `Date` the outbox rewrites as the message leaves does not break it.
//!
//! Encryption goes to every `To` and `Cc` recipient's key and to the sender's own, so the copy
//! the server files in Sent can be read. A recipient with no key refuses the send, naming them:
//! nothing is ever sent in the clear because a key was missing.
//!
//! `Bcc` with encryption is refused. An encrypted message names the key of every recipient it is
//! encrypted to, so a blind recipient's key id would be in the copy every other recipient gets —
//! the one thing `Bcc` promises they will not learn. Encrypting a separate copy per blind
//! recipient would keep the promise, but the outbox holds one submission per draft and a partial
//! failure there would deliver to some and not others with nothing to show it; anonymous
//! recipient ids would hide who but still show how many. Refusing is the only choice that
//! cannot leak; the user can send the blind copy as a message of its own.

use super::keys::{key_for, own_key, unlocking, with_revokers};
use super::{PgpError, open_message};
use crate::protect::Seal;
use crate::runtime::crypto::instant;
use crate::runtime::reading;
use email_crypto::openpgp::autocrypt::{Header, PreferEncrypt};
use email_crypto::openpgp::{self, Fingerprint, PublicKey, Unlocking};
use jiff::Timestamp;
use mail_domain::mime::Parsed;
use mail_domain::*;
use mail_logic::protection::Ask;
use mail_logic::protection::pgp::Protected;
use mail_logic::protection::{Protection, Scheme};
use mail_store::SqliteStore;

/// OpenPGP, as a way of protecting a message.
#[derive(Debug, Clone, Copy)]
pub struct OpenPgp;

/// The sender's own key: what the store keeps of it, and the key itself with its designated
/// revokers' revocations checked against the keys held, as a recipient's is
/// ([`key_for`]), so the copy filed in Sent is encrypted to the key as it stands.
#[derive(Debug, Clone)]
pub struct OwnKey {
    pub record: PgpKey,
    pub cert: PublicKey,
}

impl Seal for OpenPgp {
    type Error = PgpError;
    type Other = crate::smime::Smime;
    type Own = OwnKey;
    type Cert = PublicKey;
    type Signer = Unlocking;
    type Protected = Protected;

    const SCHEME: Scheme = Scheme::OpenPgp;

    fn asked(draft: &Draft) -> Option<Mode> {
        draft.openpgp
    }

    fn own(
        store: &SqliteStore,
        address: &str,
        _now: Timestamp,
    ) -> Result<Option<OwnKey>, PgpError> {
        own_key(store, address)?
            .map(|record| {
                let cert = PublicKey::from_bytes(&record.key, &reading::crypto())?;
                Ok(OwnKey {
                    cert: with_revokers(store, cert)?,
                    record,
                })
            })
            .transpose()
    }

    fn recipient(
        store: &SqliteStore,
        address: &str,
        now: Timestamp,
    ) -> Result<Option<PublicKey>, PgpError> {
        Ok(key_for(store, address, now)?.map(|(_, cert)| cert))
    }

    fn signer(
        store: &SqliteStore,
        secrets: &crate::secrets::Vault,
        own: &OwnKey,
        ask: Ask<'_>,
    ) -> Result<Unlocking, PgpError> {
        unlocking(store, secrets, &own.record, ask)
    }

    /// With the recipients' keys gossiped inside the encrypted part, so a reply-all can be
    /// encrypted too. With one recipient there is nobody to tell.
    fn seal(
        frozen: &[u8],
        mode: Mode,
        signer: Option<&Unlocking>,
        to: Vec<(String, PublicKey)>,
        own: &OwnKey,
        now: Timestamp,
    ) -> Result<Vec<u8>, PgpError> {
        let mut recipients: Vec<PublicKey> = Vec::new();
        let mut gossip: Vec<Header> = Vec::new();
        if mode.encrypts() {
            for (address, cert) in to {
                recipients.push(cert.clone());
                gossip.push(Header::new(address, PreferEncrypt::NoPreference, cert));
            }
            recipients.push(own.cert.clone());
        }
        if gossip.len() < 2 {
            gossip.clear();
        }
        let options = openpgp::Options::default()
            .with_boundary_prefix("mailo")
            .with_gossip(&gossip);
        let rng = &mut rand::rngs::OsRng;
        let now = instant(now);
        // Signing is only asked for with a signer found for it (`Seal::keyed`).
        let signer = || {
            signer.ok_or_else(|| {
                PgpError::NoOwnKey(
                    own.record
                        .emails
                        .first()
                        .cloned()
                        .unwrap_or_else(String::new),
                )
            })
        };
        match mode {
            Mode::Sign => openpgp::sign(frozen, signer()?, now, &options, rng),
            Mode::Encrypt => openpgp::encrypt(frozen, &recipients, now, &options, rng),
            Mode::SignAndEncrypt => {
                openpgp::sign_and_encrypt(frozen, signer()?, &recipients, now, &options, rng)
            }
        }
        .map_err(PgpError::from)
    }

    fn open(
        store: &SqliteStore,
        secrets: &crate::secrets::Vault,
        message: &Message,
        ask: Ask<'_>,
        now: Timestamp,
    ) -> Result<Option<Protected>, PgpError> {
        open_message(store, secrets, message, ask, now)
    }

    fn wrap(protected: Protected) -> Protection {
        Protection::OpenPgp(Box::new(protected))
    }

    fn parts(protected: &mut Protected) -> (&mut Option<Parsed>, &mut Option<Vec<u8>>) {
        (&mut protected.shown, &mut protected.raw)
    }

    fn locked(protected: &Protected) -> Option<Fingerprint> {
        match protected.encryption {
            Encryption::Locked { key } => Some(key),
            _ => None,
        }
    }

    fn both() -> PgpError {
        PgpError::BothProtections
    }

    fn no_own(address: String) -> PgpError {
        PgpError::NoOwnKey(address)
    }

    fn blind(addresses: Vec<String>) -> PgpError {
        PgpError::BlindRecipients(addresses)
    }

    fn missing(addresses: Vec<String>) -> PgpError {
        PgpError::NoKeyFor(addresses)
    }

    /// The sender's Autocrypt header added when the identity has a key, whatever the draft asks.
    fn header(store: &SqliteStore, identity: &Identity) -> Result<Option<Vec<u8>>, PgpError> {
        let Some(own) = own_key(store, &identity.from.email)? else {
            return Ok(None);
        };
        let cert = PublicKey::from_bytes(&own.key, &reading::crypto())?;
        // `prefer-encrypt` is left unsaid: it is the user's preference to state, and nothing
        // here has asked them.
        Ok(Some(
            Header::new(
                identity.from.email.as_str(),
                PreferEncrypt::NoPreference,
                cert,
            )
            .to_field()?,
        ))
    }
}
