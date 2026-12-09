//! The two names an OpenPGP key goes by: its fingerprint, and the short key id messages carry.

use crate::Error;
use std::fmt;
use std::str::FromStr;

/// An OpenPGP key's fingerprint (RFC 9580 section 5.5.4).
///
/// Two lengths, because the key version decides the hash: SHA-1 for version 4, SHA-256 for
/// version 6. A fingerprint of any other length names no key at all. Printed as upper-case hex,
/// as every OpenPGP tool prints one, and read back from hex by [`FromStr`]. With the `serde`
/// feature it is written and read as that text.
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
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Fingerprint::V4(bytes) => bytes,
            Fingerprint::V6(bytes) => bytes,
        }
    }

    /// From raw bytes, by their length. `None` for any length that is not 20 or 32.
    ///
    /// The same as [`TryFrom<&[u8]>`](TryFrom).
    #[must_use]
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
    #[must_use]
    pub fn key_id(&self) -> KeyId {
        let window = match self {
            Fingerprint::V4(bytes) => bytes.last_chunk::<8>(),
            Fingerprint::V6(bytes) => bytes.first_chunk::<8>(),
        };
        KeyId(window.copied().unwrap_or_default())
    }
}

impl AsRef<[u8]> for Fingerprint {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl TryFrom<&[u8]> for Fingerprint {
    type Error = Error;

    fn try_from(bytes: &[u8]) -> Result<Fingerprint, Error> {
        Fingerprint::from_bytes(bytes)
            .ok_or_else(|| Error::openpgp("a fingerprint is 20 or 32 bytes"))
    }
}

impl FromStr for Fingerprint {
    type Err = Error;

    /// From hex, in either case. Spaces are not accepted.
    fn from_str(text: &str) -> Result<Fingerprint, Error> {
        let bytes = hex::decode(text).map_err(|e| Error::openpgp(e.to_string()))?;
        Fingerprint::try_from(bytes.as_slice())
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode_upper(self.as_bytes()))
    }
}

impl fmt::UpperHex for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode_upper(self.as_bytes()))
    }
}

impl fmt::LowerHex for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.as_bytes()))
    }
}

/// The eight-byte id a message uses to say which key it was encrypted to or signed by
/// (RFC 9580 section 5.5.4).
///
/// Not an identity: two keys can share one. It finds candidates, which the signature or the
/// decryption then proves or rules out. Printed as upper-case hex, and read back by
/// [`FromStr`]. With the `serde` feature it is written and read as that text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId([u8; 8]);

impl KeyId {
    /// The id's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }

    /// The all-zero id an anonymous recipient is written with (RFC 9580 section 5.1.1).
    #[must_use]
    pub fn is_wildcard(&self) -> bool {
        self.0 == [0; 8]
    }
}

impl From<[u8; 8]> for KeyId {
    fn from(bytes: [u8; 8]) -> KeyId {
        KeyId(bytes)
    }
}

impl AsRef<[u8]> for KeyId {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl FromStr for KeyId {
    type Err = Error;

    /// From 16 hex digits, in either case.
    fn from_str(text: &str) -> Result<KeyId, Error> {
        let bytes = hex::decode(text).map_err(|e| Error::openpgp(e.to_string()))?;
        <[u8; 8]>::try_from(bytes.as_slice())
            .map(KeyId)
            .map_err(|_| Error::openpgp("a key id is 8 bytes"))
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode_upper(self.0))
    }
}

impl fmt::UpperHex for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode_upper(self.0))
    }
}

impl fmt::LowerHex for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

#[cfg(feature = "serde")]
crate::text::serde_as_text!(Fingerprint);
#[cfg(feature = "serde")]
crate::text::serde_as_text!(KeyId);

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
        assert_eq!(fp.key_id(), KeyId::from([0xAB; 8]));
        assert_eq!(Fingerprint::from_bytes(&[0; 7]), None);
    }

    #[test]
    fn ids_read_back_from_their_text() {
        let fp: Fingerprint = "0123456789abcdef0123456789ABCDEF01234567".parse().unwrap();
        assert_eq!(fp.to_string().parse::<Fingerprint>().unwrap(), fp);
        assert!("0123".parse::<Fingerprint>().is_err());
        let id: KeyId = "89abcdef01234567".parse().unwrap();
        assert_eq!(id, fp.key_id());
        assert!("zz".parse::<KeyId>().is_err());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn ids_are_stored_as_upper_case_hex_text() {
        let fp = Fingerprint::V4([0xAB; 20]);
        assert_eq!(
            serde_json::to_string(&fp).unwrap(),
            format!("\"{}\"", "AB".repeat(20))
        );
        let long = Fingerprint::V6([0x01; 32]);
        assert_eq!(
            serde_json::to_string(&long).unwrap(),
            format!("\"{}\"", "01".repeat(32))
        );
        let id = KeyId::from([0x12; 8]);
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"1212121212121212\"");
        let text = serde_json::to_string(&fp).unwrap();
        assert_eq!(serde_json::from_str::<Fingerprint>(&text).unwrap(), fp);
        assert_eq!(
            serde_json::from_str::<Fingerprint>(&format!("\"{}\"", "ab".repeat(20))).unwrap(),
            fp
        );
        assert_eq!(
            serde_json::from_str::<KeyId>("\"1212121212121212\"").unwrap(),
            id
        );
        assert!(serde_json::from_str::<Fingerprint>("\"0123\"").is_err());
        assert!(serde_json::from_str::<KeyId>("\"zz\"").is_err());
    }
}
