//! The words a one-time code is found by, as data.
//!
//! The words are `otp.toml`'s, embedded and parsed once: the keywords a code stands near, the
//! words that make a "code" a code of another kind, the labels and currency marks that make a
//! number something else. This module is the typed reader; [`crate::otp::code`] is the one
//! matcher and spells none of them. A test reads every entry back and checks it is consistent.

use serde::Deserialize;
use std::sync::OnceLock;

const TEXT: &str = include_str!("../otp.toml");

/// How a keyword must sit among the letters around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Bound {
    /// A word of its own at the start, so "code" is not found in "barcode". Written in a script
    /// without spaces, it is found wherever it is.
    Start,
    /// A word of its own at both ends but for a plural `s`, so "code" is not found in "codec"
    /// nor "otp" in "otpauth".
    Both,
    /// Anywhere: Chinese and Japanese are written without spaces between words.
    Anywhere,
}

/// A word a code is found near.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Keyword {
    /// The word, in lower case.
    pub word: String,
    /// How it must sit among the letters around it.
    pub bound: Bound,
    /// Whether it says "code" itself, which a promo or a postal word beside it makes a code of
    /// another kind.
    #[serde(default)]
    pub names_code: bool,
}

/// What `otp.toml` holds.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Words {
    pub keywords: Vec<Keyword>,
    not_before_code: Vec<String>,
    not_after_code: Vec<String>,
    labels: Vec<String>,
    cjk_labels: Vec<String>,
    currency: String,
    amount_before: Vec<String>,
    amount_after: Vec<String>,
}

/// The words, parsed on first use. The file is compiled in and a test reads it, so a failure here
/// is a bug in the file that no build ships.
pub(crate) fn words() -> &'static Words {
    static WORDS: OnceLock<Words> = OnceLock::new();
    WORDS.get_or_init(|| toml::from_str(TEXT).expect("otp.toml parses"))
}

impl Words {
    /// Whether `word` just before a "code" makes it a code of another kind: a promo code, a
    /// postcode, an error code.
    pub fn not_before_code(&self, word: &str) -> bool {
        self.not_before_code.iter().any(|w| w == word)
    }

    /// Whether `words` (one or two, joined by a space) just after a "code" make it a code of
    /// another kind: un code promo, un código postal, a code review.
    pub fn not_after_code(&self, words: &str) -> bool {
        self.not_after_code.iter().any(|w| w == words)
    }

    /// Whether `word` labels a number as something other than a code: an order, an account.
    pub fn label(&self, word: &str) -> bool {
        self.labels.iter().any(|w| w == word)
    }

    /// Whether `text` holds a label in a script without spaces.
    pub fn cjk_label_in(&self, text: &str) -> bool {
        self.cjk_labels
            .iter()
            .any(|label| text.contains(label.as_str()))
    }

    /// Whether `c` marks a price on either side of its number.
    pub fn currency(&self, c: char) -> bool {
        self.currency.contains(c)
    }

    /// Whether `word` just before a number says it is an amount of money.
    pub fn amount_before(&self, word: &str) -> bool {
        self.amount_before.iter().any(|w| w == word)
    }

    /// Whether `word` just after a number says it is an amount of money.
    pub fn amount_after(&self, word: &str) -> bool {
        self.amount_after.iter().any(|w| w == word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_is_a_lower_case_word_listed_once() {
        let words = words();
        let lists: [(&str, Vec<&String>); 6] = [
            ("not_before_code", words.not_before_code.iter().collect()),
            ("not_after_code", words.not_after_code.iter().collect()),
            ("labels", words.labels.iter().collect()),
            ("cjk_labels", words.cjk_labels.iter().collect()),
            ("amount_before", words.amount_before.iter().collect()),
            ("amount_after", words.amount_after.iter().collect()),
        ];
        for (name, list) in lists {
            assert!(!list.is_empty(), "{name}");
            for (at, word) in list.iter().enumerate() {
                assert!(
                    !word.is_empty()
                        && **word == word.to_lowercase()
                        && word.trim() == word.as_str(),
                    "{name}: {word:?}"
                );
                assert!(!list[..at].contains(word), "{name}: {word} twice");
            }
        }
        assert!(!words.currency.is_empty());
        let mut seen: Vec<&str> = Vec::new();
        for keyword in &words.keywords {
            let word = keyword.word.as_str();
            assert!(
                !word.is_empty() && word == word.to_lowercase() && word.trim() == word,
                "{word:?}"
            );
            assert!(!seen.contains(&word), "{word} twice");
            seen.push(word);
        }
        // The words that say "code" are the ones the other-kind lists apply to.
        let names: Vec<&str> = words
            .keywords
            .iter()
            .filter(|k| k.names_code)
            .map(|k| k.word.as_str())
            .collect();
        assert_eq!(names, ["code", "codes", "código", "codigo"]);
    }
}
