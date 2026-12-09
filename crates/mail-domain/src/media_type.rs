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
    fn text_that_is_no_type_is_octet_stream() {
        assert_eq!(parse("nonsense"), mime::APPLICATION_OCTET_STREAM);
        assert_eq!(parse(""), mime::APPLICATION_OCTET_STREAM);
    }

    #[test]
    fn a_type_is_lowercased_and_trimmed() {
        assert_eq!(parse(" Image/PNG ").essence_str(), "image/png");
    }
}
