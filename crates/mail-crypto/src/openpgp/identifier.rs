//! The two names an OpenPGP key goes by: its fingerprint, and the short key id messages carry.

use std::fmt;

/// An OpenPGP key's fingerprint (RFC 9580 section 5.5.4).
///
/// Two lengths, because the key version decides the hash: SHA-1 for version 4, SHA-256 for
/// version 6. A fingerprint of any other length names no key at all. Printed as upper-case hex,
/// as every OpenPGP tool prints one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Fingerprint {
    /// A version 4 key's 20-byte SHA-1 fingerprint.
    V4([u8; 20]),
    /// A version 6 key's 32-byte SHA-256 fingerprint.
    V6([u8; 32]),
}

impl Fingerprint {
    /// The fingerprint's bytes.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Fingerprint::V4(bytes) => bytes,
            Fingerprint::V6(bytes) => bytes,
        }
    }

    /// From raw bytes, by their length. `None` for any length that is not 20 or 32.
    pub fn from_bytes(bytes: &[u8]) -> Option<Fingerprint> {
        match bytes.len() {
            20 => bytes.try_into().ok().map(Fingerprint::V4),
            32 => bytes.try_into().ok().map(Fingerprint::V6),
            _ => None,
        }
    }

    /// The key id a message names this key by in its encryption and signature packets.
    ///
    /// The last eight bytes of a version 4 fingerprint, and the first eight of a version 6 one
    /// (RFC 9580 sections 5.5.4.2 and 5.5.4.3).
    pub fn key_id(&self) -> KeyId {
        let bytes = self.as_bytes();
        let window = match self {
            Fingerprint::V4(_) => &bytes[12..20],
            Fingerprint::V6(_) => &bytes[..8],
        };
        let mut id = [0u8; 8];
        id.copy_from_slice(window);
        KeyId(id)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode_upper(self.as_bytes()))
    }
}

/// The eight-byte id a message uses to say which key it was encrypted to or signed by
/// (RFC 9580 section 5.5.4).
///
/// Not an identity: two keys can share one. It finds candidates, which the signature or the
/// decryption then proves or rules out. Printed as upper-case hex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId(pub [u8; 8]);

impl KeyId {
    /// The all-zero id an anonymous recipient is written with (RFC 9580 section 5.1.1).
    pub fn is_wildcard(&self) -> bool {
        self.0 == [0; 8]
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode_upper(self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_v4_key_id_is_the_fingerprints_tail() {
        let fp = Fingerprint::from_bytes(
            &hex::decode("0123456789ABCDEF0123456789ABCDEF01234567").unwrap(),
        )
        .unwrap();
        assert_eq!(fp.key_id().to_string(), "89ABCDEF01234567");
        assert_eq!(fp.to_string(), "0123456789ABCDEF0123456789ABCDEF01234567");
    }

    #[test]
    fn a_v6_key_id_is_the_fingerprints_head() {
        let fp = Fingerprint::V6([0xAB; 32]);
        assert_eq!(fp.key_id(), KeyId([0xAB; 8]));
        assert_eq!(Fingerprint::from_bytes(&[0; 7]), None);
    }
}
