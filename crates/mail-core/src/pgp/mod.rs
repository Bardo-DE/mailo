//! OpenPGP from the user's side: keys, reading protected mail, and sending it.
//!
//! The pieces: [`keys`] makes, imports, exports and forgets keys; [`read`] opens a message when
//! the reader shows it; [`send`] seals an outgoing one as Send is pressed. The cryptography is
//! `email_crypto::openpgp`'s, the keyring and the Web Key Directory are `mail_core::runtime`'s, and this
//! module decides which keys to use.

pub mod keys;
pub mod read;
pub mod seal;

pub use keys::{Imported, Lock, own_key};
pub use read::{open_bytes, open_message};
pub use seal::OpenPgp;

use crate::runtime::RuntimeError;
use crate::runtime::crypto::to_domain;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_domain::{KeySource, PgpKey};
use mail_store::{Store, StoreError};

/// Why an OpenPGP step could not be done, named so the caller can say what to do about it.
#[derive(Debug, thiserror::Error)]
pub enum PgpError {
    /// Encryption was asked for and these recipients have no key to encrypt to.
    #[error(
        "no OpenPGP key for {}; nothing was sent. Find or import one, or send without encrypting",
        .0.join(", ")
    )]
    NoKeyFor(Vec<String>),
    /// Encryption was asked for with blind recipients, whose key ids every recipient would see.
    #[error(
        "an encrypted message can’t have Bcc recipients ({}): every recipient would see the \
         blind ones' key ids. Send them a separate message",
        .0.join(", ")
    )]
    BlindRecipients(Vec<String>),
    /// Signing or encrypting was asked for from an identity with no key of its own.
    #[error("{0} has no OpenPGP key")]
    NoOwnKey(String),
    /// A protected key's passphrase was not given, or was wrong.
    #[error("the OpenPGP key {0} needs its passphrase; none was given, or it was wrong")]
    Locked(Fingerprint),
    #[error("{0} is not the address of any of your identities")]
    NoIdentity(String),
    /// A draft asks for OpenPGP and S/MIME at once (`crate::smime::send`).
    #[error(
        "a message is protected with OpenPGP or with S/MIME, not both; choose one before sending"
    )]
    BothProtections,
    #[error("{address} already has an OpenPGP key, {fingerprint}")]
    AlreadyHasKey {
        address: String,
        fingerprint: Fingerprint,
    },
    #[error(
        "the secret key {fingerprint} is for {}, none of which is one of your identities",
        addresses.join(", ")
    )]
    NotYours {
        fingerprint: Fingerprint,
        addresses: Vec<String>,
    },
    #[error("no OpenPGP key {0}")]
    NoKey(String),
    #[error("the secret half of {0} is not in your keyring")]
    NoSecret(Fingerprint),
    #[error(
        "the secret half of {0} is in your keyring, and deleting it means mail encrypted to it \
         can never be read again. Export it first, then delete it together with its secret half"
    )]
    SecretWouldBeLost(Fingerprint),
    #[error("{0}")]
    Crypto(email_crypto::Error),
    #[error("{0}")]
    Runtime(#[from] RuntimeError),
    #[error("store: {0}")]
    Store(#[from] StoreError),
}

impl PgpError {
    /// The step that mends this, when there is one: the front end words it.
    pub fn remedy(&self) -> Option<mail_logic::remedy::Remedy> {
        use mail_logic::remedy::Remedy;
        match self {
            PgpError::NoKeyFor(_) => Some(Remedy::FindPgpKey),
            PgpError::NoOwnKey(address) => Some(Remedy::MakePgpKey {
                address: address.clone(),
            }),
            PgpError::SecretWouldBeLost(fingerprint) => Some(Remedy::ExportPgpSecret {
                fingerprint: *fingerprint,
            }),
            _ => None,
        }
    }
}

impl From<email_crypto::Error> for PgpError {
    fn from(e: email_crypto::Error) -> Self {
        if let email_crypto::ErrorKind::KeyLocked { fingerprint } = e.kind() {
            return PgpError::Locked(fingerprint);
        }
        PgpError::Crypto(e)
    }
}

/// A count that moves whenever the keys or certificates this process holds or trusts change —
/// imported, made, deleted, trusted, or learnt from arriving mail. Shared by OpenPGP and S/MIME
/// (`crate::runtime::epoch`): a cache of opened messages keeps the count it was made under and
/// opens them again when it has moved.
pub fn epoch() -> u64 {
    crate::runtime::epoch::keys()
}

fn epoch_changed() {
    crate::runtime::epoch::keys_changed();
}

impl crate::mail::CryptoOps<'_> {
    /// Ask `address`'s domain for its key, keeping nothing ([`find_address`]).
    pub async fn find_address(&self, address: &str) -> Result<Option<PgpKey>, PgpError> {
        find_address(address, self.0.now()).await
    }

    /// The To and Cc addresses of an encrypted draft that have no key yet, each asked of its
    /// domain's Web Key Directory.
    pub async fn discover(&self, addresses: &[String]) -> Vec<Discovered> {
        discover(self.0.store(), addresses, self.0.now()).await
    }
}

/// Ask `address`'s domain for its key (Web Key Directory), and say what it publishes, keeping
/// nothing: [`keys::keep`] keeps it. No other server is asked. Needs the network.
pub async fn find_address(address: &str, now: Timestamp) -> Result<Option<PgpKey>, PgpError> {
    let http = mail_net::wkd::client().map_err(RuntimeError::from)?;
    let Some(cert) = mail_net::wkd::lookup(&http, address, now, &crate::runtime::reading::crypto())
        .await
        .map_err(RuntimeError::from)?
    else {
        return Ok(None);
    };
    Ok(Some(to_domain::pgp_key(
        &cert,
        KeySource::Wkd,
        now,
        &[address],
    )?))
}

/// [`find_address`], keeping what it finds: the key as now held, or `None`.
pub async fn lookup_address(
    store: &Store,
    address: &str,
    now: Timestamp,
) -> Result<Option<PgpKey>, PgpError> {
    match find_address(address, now).await? {
        Some(found) => Ok(Some(keys::keep(store, found).await?)),
        None => Ok(None),
    }
}

/// What asking one address's domain for its key came to.
#[derive(Debug)]
pub struct Discovered {
    pub address: String,
    pub outcome: Discovery,
}

/// How a key lookup for an address ended.
#[derive(Debug)]
pub enum Discovery {
    /// The domain published a key, now kept.
    Found(PgpKey),
    /// The domain publishes none.
    NoKey,
    /// The domain could not be asked.
    Failed(PgpError),
}

/// The To and Cc addresses of an encrypted draft that have no key yet, each asked of its
/// domain's Web Key Directory. An address that already has a key is not asked about and is
/// absent from the answer.
pub async fn discover(store: &Store, addresses: &[String], now: Timestamp) -> Vec<Discovered> {
    let mut discovered = Vec::new();
    for address in addresses {
        if has_key(store, address, now).await {
            continue;
        }
        let outcome = match lookup_address(store, address, now).await {
            Ok(Some(key)) => Discovery::Found(key),
            Ok(None) => Discovery::NoKey,
            Err(e) => Discovery::Failed(e),
        };
        discovered.push(Discovered {
            address: address.clone(),
            outcome,
        });
    }
    discovered
}

/// Whether a key to encrypt to is held for `address`. A store that cannot say holds none that is
/// known of, so the address is asked about.
async fn has_key(store: &Store, address: &str, now: Timestamp) -> bool {
    let Ok(mut read) = store.read().await else {
        return false;
    };
    matches!(keys::key_for(&mut read, address, now).await, Ok(Some(_)))
}
