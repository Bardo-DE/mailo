//! What arriving mail taught about keys, kept under the rules for keeping it.
//!
//! The decision ([`mail_logic::keys`]) is made against what is held at the moment of writing, so
//! it is read and written inside the transaction the message is written in, by the one function
//! here, over whichever store holds the rows ([`Held`]).

use crate::StoreError;
use email_crypto::openpgp::Fingerprint;
use email_crypto::smime;
use mail_domain::{AutocryptPeer, PgpKey, SmimeCert, Taught};
use mail_logic::keys;

/// The key rows a lesson reads and writes.
pub(crate) trait Held {
    fn autocrypt_peer(&mut self, address: &str) -> Result<Option<AutocryptPeer>, StoreError>;
    fn put_autocrypt_peer(&mut self, peer: &AutocryptPeer) -> Result<(), StoreError>;
    fn pgp_key(&mut self, fingerprint: Fingerprint) -> Result<Option<PgpKey>, StoreError>;
    fn put_pgp_key(&mut self, key: PgpKey) -> Result<PgpKey, StoreError>;
    fn smime_cert(
        &mut self,
        fingerprint: smime::Fingerprint,
    ) -> Result<Option<SmimeCert>, StoreError>;
    fn put_smime_cert(&mut self, cert: SmimeCert) -> Result<SmimeCert, StoreError>;
}

/// Keep what `taught` says, and whether that changed the keys or certificates held. What is
/// written is [`mail_logic::keys`]'s decision.
pub(crate) fn learn(held: &mut impl Held, taught: &Taught) -> Result<bool, StoreError> {
    match taught {
        Taught::Autocrypt { sighting, key } => {
            let before = held.autocrypt_peer(&sighting.address)?;
            let lesson = keys::autocrypt(before.as_ref(), sighting, key.as_ref());
            let mut changed = false;
            if let Some(key) = lesson.key {
                let was = held.pgp_key(key.fingerprint)?;
                let now = held.put_pgp_key(key)?;
                changed = keys::key_changed(was.as_ref(), &now);
            }
            if let Some(peer) = lesson.peer {
                held.put_autocrypt_peer(&peer)?;
            }
            Ok(changed)
        }
        Taught::Signer(cert) => {
            let was = held.smime_cert(cert.fingerprint)?;
            let now = held.put_smime_cert(cert.clone())?;
            Ok(keys::cert_changed(was.as_ref(), &now))
        }
    }
}
