//! The line that introduces a quote: "On Monday, Ada wrote:", "Am Dienstag schrieb Cy:".
//!
//! The words are `attribution.toml`'s, embedded and parsed once, one entry per language; this
//! module is the typed reader and the one matcher. The folded tail of a reply ([`crate::quote`])
//! and the block parser (a quote's attribution) both ask it, and so does the reader's list of
//! folded messages, so a language is added in the file and is known to every path at once.
//!
//! The caller decides that a quote follows the line; the match itself is a phrase on a word
//! boundary, then at most a short name and a colon. `rewrote` does not match `wrote`, a match
//! inside a URL does not count, and a line of dashes is a rule, and rules are not people.

use serde::Deserialize;
use std::sync::OnceLock;

const TEXT: &str = include_str!("../attribution.toml");

/// The longest line taken for an introduction rather than a paragraph, in characters.
const LONGEST: usize = 400;

/// The most words that may follow the phrase: the name German puts after its verb
/// ("schrieb Ada Lovelace:").
const NAME_WORDS: usize = 4;

/// One language's way of introducing a quote.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Language {
    /// What to call it.
    pub name: String,
    /// The lower-case phrases a client ends the line with before the sender's name and the colon.
    pub phrases: Vec<String>,
    /// A line a client of that language writes.
    pub example: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    language: Vec<Language>,
}

/// The languages the reader knows an introduction in, parsed on first use. The file is compiled in and a test reads it, so a failure
/// here is a bug in the file that no build ships.
pub fn languages() -> &'static [Language] {
    static LANGUAGES: OnceLock<Vec<Language>> = OnceLock::new();
    LANGUAGES.get_or_init(|| {
        let file: File = toml::from_str(TEXT).expect("attribution.toml parses");
        file.language
    })
}

/// Whether `line` is the "so-and-so wrote:" line in front of a quote.
pub fn is_attribution(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty() || line.chars().count() > LONGEST || is_dash_rule(line) {
        return false;
    }
    let line = line.to_lowercase();
    languages()
        .iter()
        .flat_map(|language| &language.phrases)
        .any(|phrase| ends_with_phrase(&line, phrase))
}

/// Whether the lower-case `line` holds `phrase` on word boundaries, outside a URL, followed by at
/// most a short name and a colon.
fn ends_with_phrase(line: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(rel) = line.get(from..).and_then(|rest| rest.find(phrase)) {
        let at = from + rel;
        let end = at + phrase.len();
        let before = line[..at].chars().next_back();
        let after = line.get(end..).and_then(|rest| rest.chars().next());
        let first = phrase.chars().next();
        let last = phrase.chars().next_back();
        // A script written without spaces has no word to be a part of.
        let bounded = !joins(before, first) && !joins(after, last);
        if bounded && !inside_url(line, at) {
            let trailing = line[end..].trim().trim_end_matches([':', '：']).trim();
            if trailing.split_whitespace().count() <= NAME_WORDS {
                return true;
            }
        }
        from = end.max(from + 1);
    }
    false
}

/// Whether `neighbour` and the `edge` of a phrase are letters of one word.
fn joins(neighbour: Option<char>, edge: Option<char>) -> bool {
    let spaced = |c: char| !('\u{4e00}'..='\u{9fff}').contains(&c);
    neighbour.is_some_and(|n| n.is_alphanumeric() && spaced(n))
        && edge.is_some_and(|e| e.is_alphanumeric() && spaced(e))
}

fn inside_url(line: &str, index: usize) -> bool {
    let start = line[..index]
        .rfind(char::is_whitespace)
        .map(|at| at + line[at..].chars().next().map(char::len_utf8).unwrap_or(0))
        .unwrap_or(0);
    let rest = line.get(index..).unwrap_or("");
    let end = rest
        .find(char::is_whitespace)
        .map(|at| index + at)
        .unwrap_or(line.len());
    let Some(token) = line.get(start..end) else {
        return false;
    };
    token.contains("://") || token.starts_with("www.") || token.starts_with("mailto:")
}

fn is_dash_rule(line: &str) -> bool {
    let line = line.trim();
    line.len() >= 3
        && line.chars().any(|ch| matches!(ch, '-' | '_' | '=' | '*'))
        && line
            .chars()
            .all(|ch| matches!(ch, '-' | '_' | '=' | '*' | ' ' | '\t'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Block, RemoteImages, SanitizePolicy, from_html, from_text, sanitize};
    use mail_mime::Flowed;

    fn attributed(blocks: &[Block]) -> bool {
        blocks.iter().any(|block| {
            matches!(
                block,
                Block::Quote {
                    attribution: Some(_),
                    ..
                }
            )
        })
    }

    #[test]
    fn the_file_is_consistent() {
        let mut names = Vec::new();
        for language in languages() {
            assert!(!names.contains(&language.name), "{} twice", language.name);
            names.push(language.name.clone());
            assert!(!language.phrases.is_empty(), "{}", language.name);
            for phrase in &language.phrases {
                assert!(
                    !phrase.is_empty()
                        && *phrase == phrase.to_lowercase()
                        && phrase.trim() == phrase,
                    "{}: {phrase:?} is not a lower-case phrase",
                    language.name
                );
            }
            assert!(
                language
                    .phrases
                    .iter()
                    .any(|phrase| language.example.to_lowercase().contains(phrase.as_str())),
                "{}: its example holds none of its phrases",
                language.name
            );
        }
    }

    /// Every language's example is an introduction to every path that reads the words: the matcher,
    /// the fold of a plain tail, the fold of an HTML tail, and the block parser over plain text and
    /// over HTML.
    #[test]
    fn every_language_is_recognised_by_every_path() {
        for language in languages() {
            let name = &language.name;
            let line = language.example.as_str();
            assert!(is_attribution(line), "{name}: matcher: {line}");

            let plain = format!("Fine.\n\n{line}\n> Ten?\n");
            let at = crate::quote::plain_tail(&plain).unwrap_or_else(|| panic!("{name}: no tail"));
            assert_eq!(
                &plain[at..],
                format!("{line}\n> Ten?\n"),
                "{name}: plain fold"
            );

            let html = format!("<p>Fine.</p><p>{line}</p><blockquote><p>Ten?</p></blockquote>");
            let folded = crate::quote::fold_html(&html);
            assert!(
                folded.contains(&format!("mailo-quoted\"><p>{line}</p>")),
                "{name}: html fold: {folded}"
            );

            let document = from_text(&format!("Fine.\n\n{line}\n> Ten?\n"), Flowed::Fixed);
            assert!(attributed(&document.blocks), "{name}: block text");

            let safe = sanitize(
                &format!("<p>{line}</p><blockquote><p>Ten?</p></blockquote>"),
                SanitizePolicy {
                    remote_images: RemoteImages::Allowed,
                    ..SanitizePolicy::CURRENT
                },
            );
            let document = from_html(&safe, &[], RemoteImages::Blocked);
            assert!(attributed(&document.blocks), "{name}: block html");
        }
    }

    #[test]
    fn what_is_not_an_introduction_is_left_alone() {
        for line in [
            "I rewrote the parser:",
            "https://example.test/wrote",
            "----------",
            "",
            "He wrote that the plan, which nobody has seen, is final",
        ] {
            assert!(!is_attribution(line), "{line:?}");
        }
        assert!(is_attribution(
            "On Mon, 3 Jun 2026, Ada <ada@example.test> wrote:"
        ));
        assert!(is_attribution("Ada写道："));
    }
}
