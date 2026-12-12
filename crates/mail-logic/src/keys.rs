//! What arriving mail teaches about keys, as the rows it asks to be written.
//!
//! A lesson is decided against what is held at the moment of writing, so the store reads what
//! these functions take, inside the transaction the message is written in, and writes what they
//! return.

use mail_domain::{AutocryptPeer, PgpKey, Sighting, SmimeCert, autocrypt};

/// The rows an Autocrypt sighting asks to be written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lesson {
    /// The key to keep, when the rules took this header as the newest the peer has sent.
    pub key: Option<PgpKey>,
    /// The peer's state, when it is not what was held.
    pub peer: Option<AutocryptPeer>,
}

/// What a `sighting` of `peer`'s Autocrypt header, carrying `key`, asks to be written, given the
/// state held before it. A stranger who sent no header leaves no state.
pub fn autocrypt(
    before: Option<&AutocryptPeer>,
    sighting: &Sighting,
    key: Option<&PgpKey>,
) -> Lesson {
    if before.is_none() && sighting.header.is_none() {
        return Lesson::default();
    }
    let after = autocrypt::update(before.cloned(), sighting);
    let key = match (key, &after, &sighting.header) {
        (Some(key), Some(peer), Some((fingerprint, _)))
            if peer.autocrypt_timestamp == Some(sighting.at) && peer.key == Some(*fingerprint) =>
        {
            Some(key.clone())
        }
        _ => None,
    };
    Lesson {
        key,
        peer: after.filter(|peer| Some(peer) != before),
    }
}

/// Whether writing `now` over `was` changed the keys held: a key not held before, or one held
/// with other bytes or addresses. Seeing a key again that is already held, byte for byte,
/// changes nothing.
pub fn key_changed(was: Option<&PgpKey>, now: &PgpKey) -> bool {
    was.is_none_or(|was| was.key != now.key || was.emails != now.emails)
}

/// Whether writing `now` over `was` changed the certificates held, as [`key_changed`].
pub fn cert_changed(was: Option<&SmimeCert>, now: &SmimeCert) -> bool {
    was.is_none_or(|was| was.chain != now.chain || was.emails != now.emails)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::testing::at;

    fn sighting(header: bool) -> Sighting {
        Sighting {
            address: "peer@example.test".to_owned(),
            at: at(100),
            header: header.then(|| {
                (
                    email_crypto::openpgp::Fingerprint::V4([7; 20]),
                    email_crypto::openpgp::autocrypt::PreferEncrypt::default(),
                )
            }),
        }
    }

    #[test]
    fn a_stranger_who_sent_no_header_leaves_nothing() {
        assert_eq!(autocrypt(None, &sighting(false), None), Lesson::default());
    }

    #[test]
    fn a_first_header_writes_the_peer_and_not_a_key_it_did_not_carry() {
        let lesson = autocrypt(None, &sighting(true), None);
        assert!(lesson.peer.is_some());
        assert_eq!(lesson.key, None);
    }

    #[test]
    fn the_same_sighting_again_writes_nothing() {
        let first = autocrypt(None, &sighting(true), None).peer;
        let again = autocrypt(first.as_ref(), &sighting(true), None);
        assert_eq!(again, Lesson::default());
    }
}
