//! What arriving mail teaches about keys, as the rows it asks to be written.
//!
//! A lesson is decided against what is held at the moment of writing, so the store reads what
//! these functions take, inside the transaction the message is written in, and writes what they
//! return.

use std::cmp::Reverse;

use mail_domain::{AutocryptPeer, KeyTrust, PgpKey, Sighting, SmimeCert, autocrypt};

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

/// A recipient's keys, best first: one the user verified, then by how it arrived
/// ([`mail_domain::KeySource::rank`]), then the most recently seen, then by fingerprint so the
/// order is total.
pub fn preferred_keys(mut keys: Vec<PgpKey>) -> Vec<PgpKey> {
    keys.sort_by_key(|key| {
        (
            Reverse(key.trust == KeyTrust::Verified),
            Reverse(key.source.rank()),
            Reverse(key.last_seen),
            key.fingerprint,
        )
    });
    keys
}

/// An address's certificates, best first: one the user trusts, then by how it arrived
/// ([`mail_domain::CertSource::rank`]), then the one valid longest, then the most recently seen,
/// then by fingerprint so the order is total.
pub fn preferred_certs(mut certs: Vec<SmimeCert>) -> Vec<SmimeCert> {
    certs.sort_by_key(|cert| {
        (
            Reverse(cert.trust == KeyTrust::Verified),
            Reverse(cert.source.rank()),
            Reverse(cert.not_after),
            Reverse(cert.last_seen),
            cert.fingerprint,
        )
    });
    certs
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::testing::at;

    fn key(byte: u8, source: mail_domain::KeySource, seen: i64) -> PgpKey {
        let fingerprint = email_crypto::openpgp::Fingerprint::V4([byte; 20]);
        PgpKey {
            fingerprint,
            key_ids: vec![fingerprint.key_id()],
            user_ids: Vec::new(),
            emails: Vec::new(),
            key: vec![byte],
            source,
            first_seen: at(seen),
            last_seen: at(seen),
            trust: KeyTrust::Unverified,
            secret: mail_domain::SecretHeld::Absent,
            created: None,
            expires: None,
        }
    }

    fn cert(byte: u8, source: mail_domain::CertSource, seen: i64, expires: i64) -> SmimeCert {
        SmimeCert {
            fingerprint: email_crypto::smime::Fingerprint::from([byte; 32]),
            subject: String::new(),
            issuer: String::new(),
            serial: String::new(),
            emails: Vec::new(),
            not_before: at(0),
            not_after: at(expires),
            der: vec![byte],
            chain: Vec::new(),
            source,
            first_seen: at(seen),
            last_seen: at(seen),
            trust: KeyTrust::Unverified,
            secret: mail_domain::SecretHeld::Absent,
        }
    }

    #[test]
    fn keys_come_verified_first_then_by_source_then_newest() {
        use mail_domain::KeySource::{Autocrypt, Gossip};
        let verified = PgpKey {
            trust: KeyTrust::Verified,
            ..key(4, Gossip, 0)
        };
        let order: Vec<u8> = preferred_keys(vec![
            key(1, Gossip, 90),
            key(2, Autocrypt, 10),
            key(3, Autocrypt, 20),
            verified,
        ])
        .iter()
        .map(|key| key.key[0])
        .collect();
        assert_eq!(order, [4, 3, 2, 1]);
    }

    #[test]
    fn certificates_come_trusted_first_then_by_source_then_longest_valid_then_newest() {
        use mail_domain::CertSource::{Imported, Received};
        let trusted = SmimeCert {
            trust: KeyTrust::Verified,
            ..cert(4, Received, 0, 1)
        };
        let order: Vec<u8> = preferred_certs(vec![
            cert(1, Received, 99, 999),
            cert(2, Imported, 1, 10),
            cert(3, Imported, 1, 20),
            trusted,
        ])
        .iter()
        .map(|cert| cert.der[0])
        .collect();
        assert_eq!(order, [4, 3, 2, 1]);
    }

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
