//! The name a certificate goes by: the hash of its DER encoding.

use crate::{Error, Result};
use std::str::FromStr;

/// A certificate's SHA-256 fingerprint: the hash of its DER encoding. Printed as upper-case hex,
/// as certificate viewers print one, and read back from hex by [`FromStr`]. With the `serde`
/// feature it is written and read as that text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// The fingerprint's 32 bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl From<[u8; 32]> for Fingerprint {
    fn from(bytes: [u8; 32]) -> Fingerprint {
        Fingerprint(bytes)
    }
}

impl AsRef<[u8]> for Fingerprint {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl FromStr for Fingerprint {
    type Err = Error;

    /// From 64 hex digits, in either case.
    fn from_str(text: &str) -> Result<Fingerprint> {
        let bytes = hex::decode(text).map_err(|e| Error::smime(e.to_string()))?;
        <[u8; 32]>::try_from(bytes.as_slice())
            .map(Fingerprint)
            .map_err(|_| Error::smime("a certificate fingerprint is 32 bytes"))
    }
}

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&hex::encode_upper(self.0))
    }
}

impl std::fmt::UpperHex for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&hex::encode_upper(self.0))
    }
}

impl std::fmt::LowerHex for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

#[cfg(feature = "serde")]
crate::text::serde_as_text!(Fingerprint);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_reads_back_from_what_it_prints() {
        let text = "00112233445566778899AABBCCDDEEFF00112233445566778899AABBCCDDEEFF";
        let fp: Fingerprint = text.to_ascii_lowercase().parse().unwrap();
        assert_eq!(fp.to_string(), text);
        assert!("0011".parse::<Fingerprint>().is_err());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_fingerprint_is_stored_as_upper_case_hex_text() {
        let fp = Fingerprint::from([0x5A; 32]);
        let text = serde_json::to_string(&fp).unwrap();
        assert_eq!(text, format!("\"{}\"", "5A".repeat(32)));
        assert_eq!(serde_json::from_str::<Fingerprint>(&text).unwrap(), fp);
        assert!(serde_json::from_str::<Fingerprint>("\"5A\"").is_err());
    }
}
