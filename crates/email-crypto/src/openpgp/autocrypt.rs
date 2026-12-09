//! Autocrypt Level 1 headers: `Autocrypt:` on the outside of a message, `Autocrypt-Gossip:`
//! inside an encrypted one.
//!
//! A header is `attribute=value` pairs separated by `;`: `addr`, optionally `prefer-encrypt`,
//! and `keydata`, the sender's public key in base64. An attribute whose name begins with `_` is
//! optional and ignored; any other unknown attribute makes the whole header unusable, which is
//! how the spec leaves room to add critical ones later.

use super::keys::{Key, PublicKey, read_keys};
use crate::entity::Entity;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use email_headers::header::{field_value, fields, is_named, split_head};

/// What an Autocrypt header's `prefer-encrypt` attribute says (Autocrypt Level 1, "The
/// Autocrypt Header").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PreferEncrypt {
    /// No `prefer-encrypt` attribute, or one with a value the specification does not define.
    #[default]
    NoPreference,
    /// `prefer-encrypt=mutual`: encrypt by default when both sides said so.
    Mutual,
}

/// One usable Autocrypt or Autocrypt-Gossip header.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Header {
    /// The address the key is for: the `addr` attribute. Lower-cased when read from a message.
    pub addr: String,
    /// The `prefer-encrypt` attribute.
    pub prefer_encrypt: PreferEncrypt,
    /// The `keydata` attribute: the key.
    pub key: PublicKey,
}

impl Header {
    /// A header for `addr` carrying `key`.
    #[must_use]
    pub fn new(addr: impl Into<String>, prefer_encrypt: PreferEncrypt, key: PublicKey) -> Header {
        Header {
            addr: addr.into().trim().to_owned(),
            prefer_encrypt,
            key,
        }
    }

    /// The one usable `Autocrypt:` header of a message from `from`, if it has exactly one.
    ///
    /// Ignored, as the spec says, when there are several, when its `addr` is not the `From`
    /// address, and on a `multipart/report` — a bounce or a receipt carries the original's
    /// headers and speaks for nobody.
    #[must_use]
    pub fn from_message(raw: &[u8], from: &str) -> Option<Header> {
        let entity = Entity::of(raw);
        if entity.content_type().mime == "multipart/report" {
            return None;
        }
        let found: Vec<Header> = fields(entity.head)
            .into_iter()
            .filter(|field| is_named(field, "Autocrypt"))
            .filter_map(|field| attributes(&field_value(field)))
            .collect();
        let [only] = <[Header; 1]>::try_from(found).ok()?;
        only.addr.eq_ignore_ascii_case(from.trim()).then_some(only)
    }

    /// The header field `Autocrypt: addr=…; [prefer-encrypt=mutual;] keydata=…`, folded, ending
    /// CRLF: what a message from `addr` carries on the outside.
    #[must_use]
    pub fn to_field(&self) -> Vec<u8> {
        self.field("Autocrypt")
    }

    /// The same as an `Autocrypt-Gossip:` field, for inside an encrypted part.
    #[must_use]
    pub fn to_gossip_field(&self) -> Vec<u8> {
        self.field("Autocrypt-Gossip")
    }

    /// The key data is folded into 76-column lines so the field stays inside RFC 5322's line
    /// limit whatever the key's size.
    fn field(&self, name: &str) -> Vec<u8> {
        let mut out = format!("{name}: addr={}; ", self.addr.trim());
        if self.prefer_encrypt == PreferEncrypt::Mutual {
            out.push_str("prefer-encrypt=mutual; ");
        }
        out.push_str("keydata=");
        let encoded = STANDARD.encode(self.key.to_bytes());
        for chunk in encoded.as_bytes().chunks(76) {
            out.push_str("\r\n ");
            // Base64 is ASCII, so any byte boundary is a character boundary.
            out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        }
        out.push_str("\r\n");
        out.into_bytes()
    }
}

/// Every usable `Autocrypt-Gossip:` header in a header block — the decrypted part's.
pub(super) fn gossip_of(head: &[u8]) -> Vec<Header> {
    fields(head)
        .into_iter()
        .filter(|field| is_named(field, "Autocrypt-Gossip"))
        .filter_map(|field| attributes(&field_value(field)))
        .collect()
}

fn attributes(text: &str) -> Option<Header> {
    let mut addr = None;
    let mut prefer_encrypt = PreferEncrypt::NoPreference;
    let mut keydata = None;
    for pair in text.split(';') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let (name, value) = pair.split_once('=')?;
        let (name, value) = (name.trim(), value.trim());
        match name.to_ascii_lowercase().as_str() {
            "addr" => addr = Some(value.to_ascii_lowercase()),
            "prefer-encrypt" if value.eq_ignore_ascii_case("mutual") => {
                prefer_encrypt = PreferEncrypt::Mutual;
            }
            "prefer-encrypt" => {}
            "keydata" => keydata = Some(value),
            other if other.starts_with('_') => {}
            _ => return None,
        }
    }
    let compact: String = keydata?.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD.decode(compact).ok()?;
    let key = match read_keys(&bytes).ok()?.into_iter().next()? {
        Key::Public(key) => *key,
        // A secret key in a header is a sender's accident; taking only its public half is the
        // most that should be done with it.
        Key::Secret(secret) => secret.public(),
    };
    Some(Header {
        addr: addr.filter(|a| a.contains('@'))?,
        prefer_encrypt,
        key,
    })
}

/// `raw` with `field` added as the last field of its header block. Nothing else moves.
#[must_use]
pub fn with_field(raw: &[u8], field: &[u8]) -> Vec<u8> {
    let (head, rest) = split_head(raw);
    let mut out = Vec::with_capacity(raw.len() + field.len());
    out.extend_from_slice(head);
    out.extend_from_slice(field);
    out.extend_from_slice(rest);
    out
}
