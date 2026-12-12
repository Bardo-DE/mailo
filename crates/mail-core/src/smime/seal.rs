//! Sending: an outgoing message made what its draft asks — signed, encrypted, both.
//!
//! Done when the bytes are frozen, as Send is pressed, for the reasons `crate::pgp::seal` gives.
//! Encryption goes to every `To` and `Cc` recipient's certificate and to the sender's own, so the
//! copy the server files in Sent can be read. A recipient with no certificate refuses the send,
//! naming them: nothing is ever sent in the clear because a certificate was missing.
//!
//! `Bcc` with encryption is refused, for OpenPGP's reason: an enveloped message names every
//! certificate it is encrypted to by issuer and serial number, so each recipient would learn the
//! blind ones'.
//!
//! A draft asks for OpenPGP or S/MIME, not both: the two wrap the same content in two different
//! envelopes, and one inside the other opens for nobody. [`Seal::check`] refuses it before anything is
//! built.

use super::certs::{cert_for, identity_of, own_cert_of};
use super::{SmimeError, open_message};
use crate::protect::Seal;
use crate::runtime::crypto::instant;
use crate::runtime::reading;
use email_crypto::smime::{self, Certificate, Identity as Signer};
use jiff::Timestamp;
use mail_domain::mime::Parsed;
use mail_domain::*;
use mail_logic::protection::Ask;
use mail_logic::protection::smime::Protected;
use mail_logic::protection::{Protection, Scheme};
use mail_store::{Reads, Store};

/// S/MIME, as a way of protecting a message.
#[derive(Debug, Clone, Copy)]
pub struct Smime;

impl Seal for Smime {
    type Error = SmimeError;
    type Other = crate::pgp::OpenPgp;
    type Own = SmimeCert;
    type Cert = Certificate;
    type Signer = Signer;
    type Protected = Protected;

    const SCHEME: Scheme = Scheme::Smime;

    fn asked(draft: &Draft) -> Option<Mode> {
        draft.smime
    }

    async fn own(
        reads: &mut impl Reads,
        address: &str,
        now: Timestamp,
    ) -> Result<Option<SmimeCert>, SmimeError> {
        Ok(own_cert_of(reads, address, now).await?)
    }

    async fn recipient(
        reads: &mut impl Reads,
        address: &str,
        now: Timestamp,
    ) -> Result<Option<Certificate>, SmimeError> {
        Ok(cert_for(reads, address, now).await?.map(|(_, cert)| cert))
    }

    /// Nothing is asked: the identity's secret has no passphrase of its own here.
    async fn signer(
        reads: &mut impl Reads,
        secrets: &crate::secrets::Vault,
        own: &SmimeCert,
        _ask: Ask<'_>,
    ) -> Result<Signer, SmimeError> {
        identity_of(reads, secrets, own).await
    }

    fn seal(
        frozen: &[u8],
        mode: Mode,
        signer: Option<&Signer>,
        to: Vec<(String, Certificate)>,
        own: &SmimeCert,
        now: Timestamp,
    ) -> Result<Vec<u8>, SmimeError> {
        let mut recipients: Vec<Certificate> = Vec::new();
        if mode.encrypts() {
            recipients.extend(to.into_iter().map(|(_, cert)| cert));
            recipients.push(Certificate::from_der(&own.der, &reading::crypto())?);
        }
        let options = smime::Options::default().with_boundary_prefix("mailo");
        let rng = &mut rand::rngs::OsRng;
        let now = instant(now);
        // Signing is only asked for with a signer found for it (`Seal::keyed`).
        let signer = || {
            signer.ok_or_else(|| {
                SmimeError::NoOwnCert(own.emails.first().cloned().unwrap_or_else(String::new))
            })
        };
        Ok(match mode {
            Mode::Sign => smime::sign(frozen, signer()?, now, &options, rng)?,
            Mode::Encrypt => smime::encrypt(frozen, &recipients, now, &options, rng)?,
            Mode::SignAndEncrypt => {
                smime::sign_and_encrypt(frozen, signer()?, &recipients, now, &options, rng)?
            }
        })
    }

    /// Nothing is asked: an identity's secret has no passphrase of its own here.
    async fn open(
        store: &Store,
        secrets: &crate::secrets::Vault,
        message: &Message,
        _ask: Ask<'_>,
        now: Timestamp,
    ) -> Result<Option<Protected>, SmimeError> {
        open_message(store, secrets, message, now).await
    }

    fn wrap(protected: Protected) -> Protection {
        Protection::Smime(Box::new(protected))
    }

    fn parts(protected: &mut Protected) -> (&mut Option<Parsed>, &mut Option<Vec<u8>>) {
        (&mut protected.shown, &mut protected.raw)
    }

    fn both() -> SmimeError {
        SmimeError::BothProtections
    }

    fn no_own(address: String) -> SmimeError {
        SmimeError::NoOwnCert(address)
    }

    fn blind(addresses: Vec<String>) -> SmimeError {
        SmimeError::BlindRecipients(addresses)
    }

    fn missing(addresses: Vec<String>) -> SmimeError {
        SmimeError::NoCertFor(addresses)
    }

    /// Only RSA certificates for mail can be encrypted to, and the sent copy is encrypted to it.
    fn own_encrypts(own: &SmimeCert, address: &str) -> Result<(), SmimeError> {
        if Certificate::from_der(&own.der, &reading::crypto()).is_ok_and(|c| c.can_encrypt()) {
            Ok(())
        } else {
            Err(SmimeError::OwnCertCannotEncrypt(address.to_owned()))
        }
    }
}
