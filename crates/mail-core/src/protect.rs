//! Protecting an outgoing message: what OpenPGP and S/MIME share, written once.
//!
//! The two schemes are the same send twice. A draft asks one of them to sign, encrypt or both;
//! nothing is sent if the other is asked too, the sender has nothing of their own to sign with,
//! a blind recipient would be named in the envelope, or a recipient has nothing to be encrypted
//! to. What differs is only whose keys, and how the bytes are sealed. [`Seal`] holds the first
//! as default methods ([`Seal::check`], [`Seal::outgoing`]) and asks the second of each scheme
//! ([`crate::pgp::OpenPgp`], [`crate::smime::Smime`]).
//!
//! Generic, not `dyn`: the caller names the scheme, and [`check_both`] is the one place that
//! names both.
//!
//! What reads the keyring is `async`: the futures of the steps that do not ask for a passphrase
//! are `Send`, so a check runs in a task. The ones that ask for one ([`Seal::signer`],
//! [`Seal::open`], [`Seal::keyed`]) hold the prompt, which is not `Sync`, across their awaits.

use crate::error::CoreError;
use crate::pgp::OpenPgp;
use crate::smime::Smime;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_domain::mime::Parsed;
use mail_domain::*;
use mail_logic::protection::Ask;
use mail_logic::protection::{Protection, Scheme};
use mail_store::Reads;
use std::future::Future;

/// One way of protecting a message: OpenPGP, or S/MIME.
pub trait Seal {
    /// Why a step could not be done, typed so the caller can say what to do about it.
    type Error: std::error::Error + Send;
    /// The other scheme: a draft asks this one or that one, never both.
    type Other: Seal;
    /// What the sender signs with and is encrypted to as well: their key or certificate record.
    type Own: Send + Sync;
    /// What a recipient is encrypted to.
    type Cert: Send;
    /// The unlocked secret that signs.
    type Signer;
    /// What opening a message of this scheme found.
    type Protected;

    /// Which scheme this is, as the reader names it.
    const SCHEME: Scheme;

    /// What `draft` asks of this scheme: its own field.
    fn asked(draft: &Draft) -> Option<Mode>;

    /// The sender's own key or certificate for `address`, when they have one to use at `now`.
    fn own(
        reads: &mut impl Reads,
        address: &str,
        now: Timestamp,
    ) -> impl Future<Output = Result<Option<Self::Own>, Self::Error>> + Send;

    /// What to encrypt to for `address` at `now`, when there is something.
    fn recipient(
        reads: &mut impl Reads,
        address: &str,
        now: Timestamp,
    ) -> impl Future<Output = Result<Option<Self::Cert>, Self::Error>> + Send;

    /// The secret that signs for `own`, unlocked: `ask` is asked for the passphrase of one that
    /// has it.
    fn signer(
        reads: &mut impl Reads,
        secrets: &crate::secrets::Vault,
        own: &Self::Own,
        ask: Ask<'_>,
    ) -> impl Future<Output = Result<Self::Signer, Self::Error>>;

    /// `frozen` made what `mode` says. `to` is every `To` and `Cc` recipient with what to
    /// encrypt to; the sender's own is added by this, so the copy filed in Sent can be read.
    fn seal(
        frozen: &[u8],
        mode: Mode,
        signer: Option<&Self::Signer>,
        to: Vec<(String, Self::Cert)>,
        own: &Self::Own,
        now: Timestamp,
    ) -> Result<Vec<u8>, Self::Error>;

    /// `message` opened: its signature checked and its encryption decrypted. `None` when it
    /// carries nothing of this scheme. `ask` is asked for a passphrase if the scheme has any.
    fn open(
        reads: &mut impl Reads,
        secrets: &crate::secrets::Vault,
        message: &Message,
        ask: Ask<'_>,
        now: Timestamp,
    ) -> impl Future<Output = Result<Option<Self::Protected>, Self::Error>>;

    /// What was found, in the form the reader keeps it.
    fn wrap(protected: Self::Protected) -> Protection;

    /// The opened message and the bytes it was parsed from, which [`open`](Seal::open) hands out
    /// and the reader must not keep.
    fn parts(protected: &mut Self::Protected) -> (&mut Option<Parsed>, &mut Option<Vec<u8>>);

    /// The key whose passphrase is needed before the message opens, when that is what was found.
    /// Defaults to none: only a scheme with passphrases can be locked.
    fn locked(_protected: &Self::Protected) -> Option<Fingerprint> {
        None
    }

    /// The refusal for a draft that asks both schemes.
    fn both() -> Self::Error;
    /// The refusal for a sender with nothing of their own to protect with.
    fn no_own(address: String) -> Self::Error;
    /// The refusal for encrypting with blind recipients.
    fn blind(addresses: Vec<String>) -> Self::Error;
    /// The refusal for recipients with nothing to be encrypted to.
    fn missing(addresses: Vec<String>) -> Self::Error;

    /// Whether the sender's own `own` can be encrypted to, so the sent copy can be read.
    /// Defaults to yes: only a scheme whose own certificate may be unable to says otherwise.
    fn own_encrypts(_own: &Self::Own, _address: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    /// A header field every message gets before it is protected, whatever the draft asks, as
    /// whole lines. Defaults to none: only OpenPGP adds one (the sender's Autocrypt key).
    fn header(
        _reads: &mut impl Reads,
        _identity: &Identity,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, Self::Error>> + Send {
        std::future::ready(Ok(None))
    }

    /// `draft` asked of this scheme, and everything sending it needs, or `None` when it asks
    /// nothing of this scheme. Every refusal is here, so that [`check`](Seal::check) and
    /// [`outgoing`](Seal::outgoing) are one reading of the keys: a draft asking the other scheme
    /// too, a sender with nothing of their own, blind recipients under encryption, and every
    /// recipient with nothing to encrypt to, named together.
    fn ready(
        reads: &mut impl Reads,
        draft: &Draft,
        identity: &Identity,
        now: Timestamp,
    ) -> impl Future<Output = Result<Option<Ready<Self>>, Self::Error>> + Send
    where
        Self: Sized,
    {
        async move {
            let Some(mode) = Self::asked(draft) else {
                return Ok(None);
            };
            if Self::Other::asked(draft).is_some() {
                return Err(Self::both());
            }
            let address = &identity.from.email;
            let Some(own) = Self::own(reads, address, now).await? else {
                return Err(Self::no_own(address.to_string()));
            };
            let mut to = Vec::new();
            if mode.encrypts() {
                if !draft.bcc.is_empty() {
                    return Err(Self::blind(
                        draft.bcc.iter().map(|a| a.email.to_string()).collect(),
                    ));
                }
                Self::own_encrypts(&own, address)?;
                let mut missing = Vec::new();
                for address in recipients(draft) {
                    match Self::recipient(reads, &address, now).await? {
                        Some(cert) => to.push((address, cert)),
                        None => missing.push(address),
                    }
                }
                if !missing.is_empty() {
                    return Err(Self::missing(missing));
                }
            }
            Ok(Some(Ready { mode, own, to }))
        }
    }

    /// What stands between `draft` and sending it as it asks, without touching the keyring: the
    /// composer asks this to warn before Send, and [`Seal::outgoing`] asks it again as the send
    /// happens.
    fn check(
        reads: &mut impl Reads,
        draft: &Draft,
        identity: &Identity,
        now: Timestamp,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send
    where
        Self: Sized,
    {
        async move { Self::ready(reads, draft, identity, now).await.map(drop) }
    }

    /// What `draft` needs of this scheme to be protected as it asks, with its keys found and
    /// the signing secret unlocked: the keyring and the passphrase prompt are used here, and
    /// only here. [`Keyed::seal`] then protects bytes with no store and no prompt.
    fn keyed(
        reads: &mut impl Reads,
        secrets: &crate::secrets::Vault,
        ask: Ask<'_>,
        draft: &Draft,
        identity: &Identity,
        now: Timestamp,
    ) -> impl Future<Output = Result<Keyed<Self>, Self::Error>>
    where
        Self: Sized,
    {
        async move {
            let header = Self::header(reads, identity).await?;
            let Some(Ready { mode, own, to }) = Self::ready(reads, draft, identity, now).await?
            else {
                return Ok(Keyed {
                    header,
                    asked: None,
                });
            };
            let signer = if mode.signs() {
                Some(Self::signer(reads, secrets, &own, ask).await?)
            } else {
                None
            };
            Ok(Keyed {
                header,
                asked: Some(Asked {
                    mode,
                    signer,
                    to,
                    own,
                }),
            })
        }
    }
}

/// What a scheme does to the bytes of one message: its header, and what it was asked.
pub struct Keyed<S: Seal> {
    header: Option<Vec<u8>>,
    asked: Option<Asked<S>>,
}

struct Asked<S: Seal> {
    mode: Mode,
    signer: Option<S::Signer>,
    to: Vec<(String, S::Cert)>,
    own: S::Own,
}

impl<S: Seal> std::fmt::Debug for Keyed<S> {
    /// The keys are not printed: only what was asked.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keyed")
            .field("mode", &self.asked.as_ref().map(|asked| asked.mode))
            .finish_non_exhaustive()
    }
}

impl<S: Seal> Keyed<S> {
    /// `frozen` — the bytes built for the wire — with the header added, then signed and
    /// encrypted as the draft asked of this scheme.
    ///
    /// Everything it needs was found by [`Seal::keyed`]; the only thing drawn here is the
    /// randomness sealing needs.
    pub fn seal(self, frozen: Vec<u8>, now: Timestamp) -> Result<Vec<u8>, S::Error> {
        // The field goes in front of the message's own, which nothing reads by position.
        let bytes = match &self.header {
            Some(field) => [field.as_slice(), frozen.as_slice()].concat(),
            None => frozen,
        };
        let Some(Asked {
            mode,
            signer,
            to,
            own,
        }) = self.asked
        else {
            return Ok(bytes);
        };
        S::seal(&bytes, mode, signer.as_ref(), to, &own, now)
    }

    /// Nothing asked of this scheme and nothing added by it.
    pub fn idle() -> Self {
        Keyed {
            header: None,
            asked: None,
        }
    }
}

/// A draft that asks a scheme for something, and the keys that will do it.
pub struct Ready<S: Seal> {
    /// What the draft asks.
    pub mode: Mode,
    /// The sender's own key or certificate.
    pub own: S::Own,
    /// Every `To` and `Cc` recipient with what to encrypt to. Empty unless `mode` encrypts.
    pub to: Vec<(String, S::Cert)>,
}

/// What stands between `draft` and sending it, whichever scheme it asks.
///
/// S/MIME is checked first, so a draft asking both is refused before OpenPGP seals anything.
pub async fn check_both(
    reads: &mut impl Reads,
    draft: &Draft,
    identity: &Identity,
    now: Timestamp,
) -> Result<(), CoreError> {
    Smime::check(reads, draft, identity, now).await?;
    OpenPgp::check(reads, draft, identity, now).await?;
    Ok(())
}

/// The addresses the message is encrypted to: `To` and `Cc`, each once, lower-cased.
fn recipients(draft: &Draft) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for address in draft.to.iter().chain(&draft.cc) {
        let email = address.email.key();
        if !out.contains(&email) {
            out.push(email);
        }
    }
    out
}

impl<S: Seal> std::fmt::Debug for Ready<S> {
    /// The keys are not printed: only what was asked.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ready")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}
