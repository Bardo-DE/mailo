//! The terms of the index a typed prefix finds: the range of them, and which are not words.
//!
//! The index holds [`search_tokens`] output. A prefix matched as typed misses `resume` when the
//! user typed `Rés`, and a `LIKE` pattern treats `%` and `_` as wildcards; so the prefix is
//! folded the way the indexer folds, and the terms it owns are the half-open range of text from
//! it to its successor.

use mail_domain::filter::search_tokens;

/// The half-open range of indexed terms that begin with a folded prefix, in byte order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixRange {
    /// The folded prefix: the first term in the range, if there is one.
    pub start: String,
    /// Exclusive upper bound. `None` only when `start` ends in a run of U+10FFFF and nothing
    /// else, which has no successor: every term at or after `start` is in the range.
    pub end: Option<String>,
}

/// The range of terms that begin with `prefix`, folded as the indexer folds, if that makes
/// exactly one token.
///
/// Empty text and punctuation fold to nothing, which is an empty suggestion list and not the
/// whole vocabulary. Several tokens are several complete terms, not one prefix: the caller
/// passes the single word being typed. UTF-8 byte order and scalar order agree, so the
/// successor of the last scalar is the successor of the prefix.
pub fn prefix_range(prefix: &str) -> Option<PrefixRange> {
    let mut tokens = search_tokens(prefix);
    let start = match tokens.len() {
        1 => tokens.pop()?,
        _ => return None,
    };
    let end = successor(&start);
    Some(PrefixRange { start, end })
}

/// The smallest text greater than every text that begins with `prefix`.
fn successor(prefix: &str) -> Option<String> {
    let chars: Vec<char> = prefix.chars().collect();
    (0..chars.len()).rev().find_map(|at| {
        next_scalar(chars[at]).map(|next| {
            chars[..at]
                .iter()
                .copied()
                .chain(std::iter::once(next))
                .collect()
        })
    })
}

fn next_scalar(c: char) -> Option<char> {
    let next = u32::from(c).checked_add(1)?;
    // The surrogate code points are not scalars: the next scalar after U+D7FF is U+E000.
    char::from_u32(if (0xD800..=0xDFFF).contains(&next) {
        0xE000
    } else {
        next
    })
}

/// Whether `term` is one of the overlapping two-character tokens the index stores for CJK
/// ideographs and kana. A query is expanded with those, and none is shown as a suggested word. A
/// single ideograph, which the index stores when a run has length one, is not a bigram.
pub fn is_cjk_bigram(term: &str) -> bool {
    let mut chars = term.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(a), Some(b), None) if continuous(a) && continuous(b)
    )
}

/// Whether `ch` is of a script written without spaces between words, as the indexer bigrams it.
fn continuous(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{30ff}'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A prefix, a term, and whether the term is in the prefix's range.
    const RANGE: &[(&str, &str, bool)] = &[
        ("zz", "zz", true),
        ("zz", "zza", true),
        // `{` is the character after `z`, and `zz{` still begins with `zz`.
        ("zz", "zz{", true),
        ("zz", "z{", false),
        ("zz", "za", false),
        ("zz", "zzz", true),
        ("%", "resume", false),
        ("%", "%", false),
        ("_", "a", false),
        ("_", "_x", false),
        ("Rés", "resume", true),
        ("RES", "resume", true),
        ("", "resume", false),
        ("電", "電子", true),
        ("電", "子郵", false),
    ];

    fn in_range(term: &str, prefix: &str) -> bool {
        prefix_range(prefix).is_some_and(|range| {
            term >= range.start.as_str() && range.end.as_deref().is_none_or(|end| term < end)
        })
    }

    #[test]
    fn a_prefix_owns_the_terms_that_begin_with_what_it_folds_to() {
        for (prefix, term, expect) in RANGE {
            assert_eq!(
                in_range(term, prefix),
                *expect,
                "prefix {prefix:?} against {term:?}"
            );
        }
    }

    #[test]
    fn a_prefix_folds_to_exactly_one_token_or_has_no_range() {
        assert_eq!(prefix_range("Rés").map(|r| r.start).as_deref(), Some("res"));
        assert_eq!(prefix_range("zz{").map(|r| r.start).as_deref(), Some("zz"));
        assert_eq!(prefix_range(""), None);
        assert_eq!(prefix_range("%"), None);
        // Three ideographs are two overlapping bigrams, not one prefix.
        assert_eq!(prefix_range("電子郵件"), None);
    }

    #[test]
    fn the_range_ends_at_the_next_text_and_a_last_scalar_carries() {
        assert_eq!(
            prefix_range("zz").and_then(|r| r.end).as_deref(),
            Some("z{")
        );
        assert_eq!(successor("a\u{10ffff}").as_deref(), Some("b"));
        assert_eq!(successor("\u{10ffff}"), None);
        assert_eq!(successor("\u{d7ff}").as_deref(), Some("\u{e000}"));
    }

    #[test]
    fn a_bigram_is_two_characters_of_a_script_without_spaces() {
        assert!(is_cjk_bigram("電子"));
        assert!(is_cjk_bigram("あい"));
        assert!(!is_cjk_bigram("電"));
        assert!(!is_cjk_bigram("resume"));
        assert!(!is_cjk_bigram("電子子"));
    }
}
