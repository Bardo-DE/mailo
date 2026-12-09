//! The line that introduces a quote: "On Monday, Ada wrote:", "Am Dienstag schrieb Cy:".
//!
//! The words are `attribution.toml`'s, written into this crate when it is built, one entry per
//! language; this module is the typed reader and the one matcher. The folded tail of a reply
//! ([`html_tail`](crate::html_tail), [`text_tail`](crate::text_tail)) and a program's own readers
//! of a quote both ask it, so a language is added in the file and is known to every path at once.
//!
//! The caller decides that a quote follows the line; the match itself is a phrase on a word
//! boundary, then at most a short name and a colon. `rewrote` does not match `wrote`, a match
//! inside a URL does not count, and a line of dashes is a rule, and rules are not people.

/// The longest line taken for an introduction rather than a paragraph, in characters.
const LONGEST: usize = 400;

/// The most words that may follow the phrase: the name German puts after its verb
/// ("schrieb Ada Lovelace:").
const NAME_WORDS: usize = 4;

/// One language's way of introducing a quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Language {
    /// What to call it.
    pub name: &'static str,
    /// The lower-case phrases a client ends the line with before the sender's name and the colon.
    pub phrases: &'static [&'static str],
    /// A line a client of that language writes.
    pub example: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

/// The languages this crate knows an introduction in.
///
/// ```
/// assert!(email_quote::languages().iter().any(|language| language.name == "English"));
/// ```
#[must_use]
pub fn languages() -> &'static [Language] {
    LANGUAGES
}

/// Whether `line` is the "so-and-so wrote:" line in front of a quote.
///
/// ```
/// assert!(email_quote::is_attribution("On Mon, 3 Jun 2026, Ada <ada@example.test> wrote:"));
/// assert!(email_quote::is_attribution("Am 3. Juni 2026 schrieb Ada:"));
/// assert!(!email_quote::is_attribution("I rewrote the parser:"));
/// ```
#[must_use]
pub fn is_attribution(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty() || line.chars().take(LONGEST + 1).count() > LONGEST || is_dash_rule(line) {
        return false;
    }
    let line = line.to_lowercase();
    languages()
        .iter()
        .flat_map(|language| language.phrases)
        .any(|phrase| ends_with_phrase(&line, phrase))
}

/// Whether the lower-case `line` holds `phrase` on word boundaries, outside a URL, followed by at
/// most a short name and a colon.
fn ends_with_phrase(line: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(rel) = line.get(from..).and_then(|rest| rest.find(phrase)) {
        let at = from + rel;
        let end = at + phrase.len();
        let before = line.get(..at).and_then(|head| head.chars().next_back());
        let after = line.get(end..).and_then(|rest| rest.chars().next());
        let first = phrase.chars().next();
        let last = phrase.chars().next_back();
        // A script written without spaces has no word to be a part of.
        let bounded = !joins(before, first) && !joins(after, last);
        if bounded && !inside_url(line, at) {
            let trailing = line
                .get(end..)
                .unwrap_or("")
                .trim()
                .trim_end_matches([':', '：'])
                .trim();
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
    let head = line.get(..index).unwrap_or("");
    let start = head.rfind(char::is_whitespace).map_or(0, |at| {
        at + head
            .get(at..)
            .and_then(|tail| tail.chars().next())
            .map_or(0, char::len_utf8)
    });
    let rest = line.get(index..).unwrap_or("");
    let end = rest
        .find(char::is_whitespace)
        .map_or(line.len(), |at| index + at);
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

    #[test]
    fn the_file_is_consistent() {
        let mut names = Vec::new();
        for language in languages() {
            assert!(!names.contains(&language.name), "{} twice", language.name);
            names.push(language.name);
            assert!(!language.phrases.is_empty(), "{}", language.name);
            for phrase in language.phrases {
                assert!(
                    !phrase.is_empty()
                        && *phrase == phrase.to_lowercase()
                        && phrase.trim() == *phrase,
                    "{}: {phrase:?} is not a lower-case phrase",
                    language.name
                );
            }
            assert!(
                language
                    .phrases
                    .iter()
                    .any(|phrase| language.example.to_lowercase().contains(phrase)),
                "{}: its example holds none of its phrases",
                language.name
            );
        }
    }

    /// Every language's example is an introduction to the matcher.
    #[test]
    fn every_language_is_recognised() {
        for language in languages() {
            assert!(
                is_attribution(language.example),
                "{}: {}",
                language.name,
                language.example
            );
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

    /// A line of any length is read in bounded time, and a very long one is a paragraph.
    #[test]
    fn a_long_line_is_a_paragraph() {
        let long = format!("{} wrote:", "a ".repeat(1_000_000));
        assert!(!is_attribution(&long));
    }
}
