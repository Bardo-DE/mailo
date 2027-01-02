//! `lookalike.toml`: the word lists the warnings are judged by, parsed once.

use std::sync::OnceLock;

const TEXT: &str = include_str!("../../lookalike.toml");

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Words {
    pub notice_words: Vec<String>,
    pub staff_words: Vec<String>,
    pub file_suffixes: Vec<String>,
}

/// The lists. The file is compiled in and the tests parse it, so a failure here is a bug in the
/// file that no build ships.
pub(super) fn words() -> &'static Words {
    static WORDS: OnceLock<Words> = OnceLock::new();
    WORDS.get_or_init(|| {
        // The invariant is the one above: the tests parse this file.
        toml::from_str(TEXT).expect("lookalike.toml parses")
    })
}
