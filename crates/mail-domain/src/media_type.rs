//! A media type is a [`mime::Mime`] everywhere in the domain; this is the one place that reads
//! one from text and the one serde shape it has.
//!
//! A part's declared type is the sender's word and often malformed, so reading one never fails:
//! text that is not a media type is `application/octet-stream`, the type for "unknown".

use mime::Mime;
use serde::{Deserialize, Deserializer, Serializer};

/// The media type `text` names, or `application/octet-stream` when it names none.
///
/// Surrounding whitespace is ignored and the type and subtype come back lowercase.
pub fn parse(text: &str) -> Mime {
    text.trim()
        .parse()
        .unwrap_or(mime::APPLICATION_OCTET_STREAM)
}

/// For `#[serde(with = "mail_domain::media_type")]`: writes the media type as its plain text.
pub fn serialize<S: Serializer>(mime: &Mime, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(mime)
}

/// For `#[serde(with = "mail_domain::media_type")]`: reads a media type from its text by
/// [`parse`], so a stored row never fails to load over a bad type.
pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Mime, D::Error> {
    let text = String::deserialize(deserializer)?;
    Ok(parse(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_is_read_trimmed_and_lowercased_or_as_octet_stream() {
        for (text, want) in [
            ("nonsense", "application/octet-stream"),
            ("", "application/octet-stream"),
            (" Image/PNG ", "image/png"),
        ] {
            assert_eq!(parse(text).essence_str(), want, "{text:?}");
        }
    }
}
