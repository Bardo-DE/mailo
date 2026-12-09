//! Query parameters that exist only to tell a sender who clicked.
//!
//! A link in a newsletter carries its destination and, beside it, a campaign name, an ad
//! network's click id or the recipient's own mailing-list id. The page opens the same without
//! them. They are taken off before the reader shows the link or opens it, so the pill shows where
//! the link goes and the browser does not hand the sender a receipt.
//!
//! Only parameters named in `tracking.toml` come off, compared whole and case-sensitively, so an
//! unknown parameter is never removed. A redirect wrapper — a click tracker's own URL with the real
//! destination in its query — is left exactly as it is: unwrapping it would change where the link
//! goes. Only the query of an `http`/`https` URL is touched; a `mailto:` query is the message's
//! subject and body. The fragment is never touched.
//!
//! Pieces are split on `&` only, as the WHATWG URL standard's `application/x-www-form-urlencoded`
//! parser does. Some servers also split on `;` (HTML 4.01 §B.2.2 suggested it), so a tracking
//! piece whose value holds a `;` is kept whole: what follows the `;` may be a parameter this
//! module does not know. Each kept piece stays byte for byte as the sender wrote it:
//! re-serializing the query would change `%20` into `+` and move a link somewhere else.

use ammonia::Url;
use serde::Deserialize;
use std::sync::OnceLock;

const TEXT: &str = include_str!("../../../tracking.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    names: Vec<String>,
}

/// The parameters removed, each a whole key, parsed on first use. The file is compiled in and a
/// test reads it, so a failure here is a bug in the file that no build ships.
fn names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let file: File = toml::from_str(TEXT).expect("tracking.toml parses");
        file.names
    })
}

/// `url` with every parameter `tracking.toml` names taken out of its query. A query that had
/// nothing else is removed, `?` and all. A query with no tracking parameter is not touched at
/// all. Anything but `http` and `https` is left alone.
pub(crate) fn strip(url: &mut Url) {
    if !matches!(url.scheme(), "http" | "https") {
        return;
    }
    let Some(query) = url.query() else {
        return;
    };
    let pieces: Vec<&str> = query.split('&').collect();
    let kept: Vec<&str> = pieces
        .iter()
        .copied()
        .filter(|piece| !is_tracking(piece))
        .collect();
    if kept.len() == pieces.len() {
        return;
    }
    // An empty piece carries nothing; once the query is rewritten anyway, a gap left by a removed
    // parameter is not kept as `&&` or a trailing `&`.
    let rest = kept
        .into_iter()
        .filter(|piece| !piece.is_empty())
        .collect::<Vec<_>>()
        .join("&");
    url.set_query((!rest.is_empty()).then_some(rest.as_str()));
}

/// Whether the key of `piece` (everything before its first `=`), percent-decoded, is one
/// `tracking.toml` names, and nothing after it could be another parameter.
fn is_tracking(piece: &str) -> bool {
    if piece.contains(';') {
        return false;
    }
    let key = piece.split_once('=').map_or(piece, |(key, _)| key);
    let key = percent_decode(key);
    names().iter().any(|name| name.as_bytes() == key.as_slice())
}

/// `%XX` escapes decoded to their bytes; a `%` not followed by two hex digits is kept as it is.
fn percent_decode(raw: &str) -> Vec<u8> {
    percent_encoding::percent_decode_str(raw).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_parameter_is_a_whole_key_named_once() {
        let mut seen: Vec<&str> = Vec::new();
        for name in names() {
            assert!(
                !name.is_empty()
                    && !name.contains(|c: char| c.is_whitespace() || "=&;%#?".contains(c)),
                "{name:?} is not a key"
            );
            assert!(!seen.contains(&name.as_str()), "{name} twice");
            seen.push(name);
            assert!(is_tracking(name), "{name}");
            assert!(is_tracking(&format!("{name}=1")), "{name}=1");
        }
        assert!(!is_tracking("UTM_SOURCE=1"), "keys are case-sensitive");
        assert!(!is_tracking("page=2"));
    }
}
