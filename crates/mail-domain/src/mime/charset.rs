//! The names mail gives its charsets that the parser does not know: the numbers Windows and Java
//! write for the East Asian ones. Text under a name the parser does not know is read as UTF-8,
//! which leaves little of it.

use mail_parser::Charset;
use std::borrow::Cow;

/// A name mail uses, lower case, and the name the parser knows the same charset by.
const ALIASES: [(&[u8], &[u8]); 11] = [
    (b"cp950", b"big5"),
    (b"ms950", b"big5"),
    (b"windows-950", b"big5"),
    (b"x-windows-950", b"big5"),
    (b"x-mswin-936", b"gbk"),
    (b"cp932", b"shift_jis"),
    (b"windows-932", b"shift_jis"),
    (b"ms949", b"euc-kr"),
    (b"cp54936", b"gb18030"),
    (b"cp65001", b"utf-8"),
    (b"utf8mb4", b"utf-8"),
];

/// `raw` with each charset its headers name, and the headers of its parts, named as the parser
/// knows it. The bytes as they came when there is none to rename, which is nearly always. What
/// is not a header is left alone: a letter may be about charsets.
pub(super) fn relabelled(raw: Cow<'_, [u8]>) -> Cow<'_, [u8]> {
    let edits = edits(&raw);
    if edits.is_empty() {
        return raw;
    }
    let mut out = Vec::with_capacity(raw.len() + edits.len() * 4);
    let mut from = 0;
    for (at, len, name) in edits {
        out.extend_from_slice(&raw[from..at]);
        out.extend_from_slice(name);
        from = at + len;
    }
    out.extend_from_slice(&raw[from..]);
    Cow::Owned(out)
}

/// Where a name to replace starts, how long it is, and what replaces it, in order.
fn edits(raw: &[u8]) -> Vec<(usize, usize, &'static [u8])> {
    let mut edits = Vec::new();
    let mut at = 0;
    let mut in_headers = true;
    // Whether the part these headers are of is a message, whose own headers come next.
    let mut encloses = false;
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if line.trim_ascii().is_empty() {
            in_headers = std::mem::take(&mut encloses);
        } else if line.starts_with(b"--") && line.get(2).is_some_and(|b| !b.is_ascii_whitespace()) {
            // A part begins, and with it its headers. A signature's `-- ` begins none.
            in_headers = true;
        } else if in_headers {
            encloses |= contains(line, b"message/rfc822");
            edits.extend(
                names_in(line)
                    .filter_map(|(start, name)| Some((at + start, name.len(), known_as(name)?))),
            );
        }
        at += line.len();
    }
    edits
}

/// Whether `line` has `word` in it, in any case.
fn contains(line: &[u8], word: &[u8]) -> bool {
    line.windows(word.len())
        .any(|part| part.eq_ignore_ascii_case(word))
}

/// The charset names of a header line, each with where it starts: after the `=?` of an encoded
/// word, and after a `charset=`.
fn names_in(line: &[u8]) -> impl Iterator<Item = (usize, &[u8])> {
    const WORD: &[u8] = b"=?";
    const PARAM: &[u8] = b"charset=";
    (0..line.len()).filter_map(|at| {
        let rest = &line[at..];
        let after = if rest.starts_with(WORD) {
            at + WORD.len()
        } else if rest.get(..PARAM.len())?.eq_ignore_ascii_case(PARAM) {
            let quoted = rest.get(PARAM.len()) == Some(&b'"');
            at + PARAM.len() + usize::from(quoted)
        } else {
            return None;
        };
        let name = &line[after..];
        let len = name
            .iter()
            .position(|b| !(b.is_ascii_alphanumeric() || b"-_.".contains(b)))
            .unwrap_or(name.len());
        Some((after, &name[..len]))
    })
}

/// What the parser calls the charset `name`, where it does not know it by that.
fn known_as(name: &[u8]) -> Option<&'static [u8]> {
    if Charset::from_label(name).is_some() {
        return None;
    }
    ALIASES
        .iter()
        .find(|(alias, _)| alias.eq_ignore_ascii_case(name))
        .map(|(_, known)| *known)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every name in the table leads to one the parser knows.
    #[test]
    fn every_alias_is_of_a_charset_the_parser_knows() {
        for (alias, known) in ALIASES {
            assert!(Charset::from_label(known).is_some(), "{known:?}");
            assert_eq!(known_as(alias), Some(known), "{alias:?} needs no alias");
        }
    }

    /// The names in headers are replaced, in a part's as in the message's, and a letter that
    /// writes one is left as it was.
    #[test]
    fn only_headers_are_relabelled() {
        let raw = b"From: =?CP950?B?bW9tbw==?= <a@b.test>\r\n\
            Content-Type: multipart/mixed; boundary=x\r\n\r\n\
            --x\r\nContent-Type: text/plain;\r\n charset=\"MS950\"\r\n\r\n\
            -- \r\nwrite charset=cp950 or =?cp950?\r\n\
            --x\r\nContent-Type: message/rfc822\r\n\r\n\
            Subject: =?cp950?B?YQ==?=\r\n\r\nhi\r\n--x--\r\n";
        let out = String::from_utf8(relabelled(Cow::Borrowed(raw)).into_owned()).unwrap();
        assert!(out.contains("=?big5?B?"), "{out}");
        assert!(out.contains("charset=\"big5\""), "{out}");
        assert!(out.contains("write charset=cp950 or =?cp950?"), "{out}");
        assert!(out.contains("Subject: =?big5?B?"), "{out}");
        let plain = b"Subject: =?utf-8?Q?a?=\r\n\r\nb";
        assert!(matches!(relabelled(Cow::Borrowed(plain)), Cow::Borrowed(_)));
    }
}
