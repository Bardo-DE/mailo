//! A `Content-ID`: the name a `cid:` URL in an HTML body refers to a part by.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A `Content-ID` without its angle brackets or surrounding whitespace, never empty.
///
/// The header writes `<logo@example>` and the HTML says `cid:logo@example`; both normalise to
/// `logo@example`, so the two compare equal. It comes from the message, so it is untrusted and
/// is only ever compared, never used to build a path.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ContentId(String);

impl ContentId {
    /// The id `text` names, or `None` when nothing is left after the brackets and whitespace.
    pub fn parse(text: &str) -> Option<Self> {
        let inner = text
            .trim()
            .trim_start_matches('<')
            .trim_end_matches('>')
            .trim();
        (!inner.is_empty()).then(|| Self(inner.to_owned()))
    }

    /// The id as it follows `cid:` in a URL.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ContentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for ContentId {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or_else(|| format!("{text:?} is not a content id"))
    }
}

impl From<ContentId> for String {
    fn from(id: ContentId) -> Self {
        id.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_what_is_left_inside_the_brackets() {
        for (text, want) in [
            (" <a@b> ", Some("a@b")),
            ("<a@b>", Some("a@b")),
            ("a@b", Some("a@b")),
            ("<>", None),
            ("  ", None),
        ] {
            let got = ContentId::parse(text);
            assert_eq!(got.as_ref().map(ContentId::as_str), want, "{text:?}");
        }
    }
}
