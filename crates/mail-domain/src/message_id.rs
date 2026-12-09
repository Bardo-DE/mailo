//! The `Message-ID` header's value, as a type.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// A usable `Message-ID`, `In-Reply-To` or `References` entry, normalized: one layer of angle
/// brackets and the surrounding space stripped, ASCII-lowercased.
///
/// Every comparison in [`crate::threading`] and every [`crate::MessageKey::Rfc`] is made on
/// this type. An id that cannot be used never becomes a value: [`RfcMessageId::parse`] returns
/// `None` for it, so a message carrying one is threaded by its references alone and can never
/// be joined to another message by id. Two messages with unusable ids are not related to each
/// other, because "broken the same way" is not evidence of anything.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RfcMessageId(String);

impl RfcMessageId {
    /// Normalize `raw`: strip angle brackets and surrounding space, ASCII-lowercase.
    ///
    /// One layer of angle brackets is removed, and only one: `<<a@b>>` keeps an inner `<a@b>`,
    /// which is then unusable. An id that is empty, or that still contains a character an
    /// `addr-spec` may never hold (ASCII whitespace, a control character, `<` or `>`), is
    /// unusable and gives `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        // `<` and `>` are ASCII, so slicing either end stays on a char boundary.
        let core = match (
            trimmed.starts_with('<'),
            trimmed.ends_with('>'),
            trimmed.len(),
        ) {
            (true, true, len) if len >= 2 => &trimmed[1..len - 1],
            _ => trimmed,
        };
        let core = core.trim();
        let unusable = core.is_empty()
            || core
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>');
        (!unusable).then(|| Self(core.to_ascii_lowercase()))
    }

    /// The normalized id, without angle brackets.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RfcMessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RfcMessageId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RfcMessageId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        Self::parse(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("not a usable Message-ID: {raw:?}")))
    }
}
