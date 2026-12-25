//! What may leave the computer in a problem report: the recent log lines, cleaned.
//!
//! A log line carries whatever the failure was about: an address, a server, a folder, a subject,
//! a path under the person's home, a server's own prose. Looking for those one kind at a time
//! misses the ones with no shape (a name, a folder), so [`clean`] works the other way round: it
//! keeps the words it knows (`report_words.txt`), short numbers and punctuation, and removes the
//! rest. When it is unsure it removes.

use std::collections::{HashSet, VecDeque};
use std::sync::LazyLock;

/// What stands where something was removed.
pub const REMOVED: &str = "…";

/// The longest a cleaned line is, in characters.
const LONGEST: usize = 400;

/// The longest number kept, in digits: a status code, a port, a small count.
const DIGITS: usize = 3;

static KNOWN: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    include_str!("../report_words.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .flat_map(str::split_whitespace)
        .collect()
});

/// The last lines of the log, cleaned as they come in, so what is held never holds more than a
/// report would share. A value: whoever keeps it decides where.
#[derive(Debug, Default)]
pub struct Recent {
    lines: VecDeque<String>,
}

impl Recent {
    /// How many lines are kept.
    pub const KEPT: usize = 300;

    /// An empty one, usable where only a constant is.
    pub const fn new() -> Self {
        Self {
            lines: VecDeque::new(),
        }
    }

    /// Keep one record: its level and target, which are the program's own words, and `message`
    /// cleaned. The oldest line goes once there are [`Self::KEPT`].
    pub fn push(&mut self, level: &str, target: &str, message: &str) {
        if self.lines.len() >= Self::KEPT {
            self.lines.pop_front();
        }
        self.lines
            .push_back(format!("{level} {target}: {}", clean(message)));
    }

    /// The lines kept, oldest first.
    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }
}

/// `line` with everything that could say who the person is, or what their mail says, removed:
/// quoted strings, paths, addresses, hosts, URLs, tokens, long numbers and every word that is not
/// known.
pub fn clean(line: &str) -> String {
    let unquoted = without_quoted(line);
    let mut out: Vec<String> = Vec::new();
    // Inside a path, which may have spaces in it: everything goes until the colon that ends it.
    let mut in_path = false;
    for chunk in unquoted.split_whitespace() {
        let ends = chunk.ends_with(':');
        let kept = if in_path || starts_path(chunk) {
            in_path = !ends;
            if ends {
                format!("{REMOVED}:")
            } else {
                REMOVED.to_owned()
            }
        } else {
            word(chunk)
        };
        let again = kept.starts_with(REMOVED) && out.last().is_some_and(|last| last == REMOVED);
        if again {
            out.pop();
        }
        out.push(kept);
    }
    out.join(" ").chars().take(LONGEST).collect()
}

/// `chunk` when it is a known word, a short number or punctuation alone, with the punctuation
/// around it; else [`REMOVED`], keeping a colon that followed.
fn word(chunk: &str) -> String {
    const AROUND: &[char] = &[
        '.', ',', ':', ';', '!', '?', '(', ')', '[', ']', '{', '}', '-', '—', '–', '…',
    ];
    let core = chunk.trim_matches(AROUND);
    let number = core.len() <= DIGITS && core.chars().all(|c| c.is_ascii_digit());
    let known = || {
        core.replace('’', "'")
            .split('-')
            .all(|part| KNOWN.contains(part.to_ascii_lowercase().as_str()))
    };
    if number || known() {
        chunk.to_owned()
    } else if chunk.ends_with(':') {
        format!("{REMOVED}:")
    } else {
        REMOVED.to_owned()
    }
}

/// Whether `chunk` begins, or holds, a path on a disk or a file address.
fn starts_path(chunk: &str) -> bool {
    let chunk = chunk.trim_start_matches(['(', '[', '{', '<', '=']);
    let drive = {
        let mut chars = chunk.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.next() == Some(':')
            && matches!(chars.next(), Some('\\' | '/'))
    };
    drive
        || chunk.starts_with(['/', '\\', '~'])
        || chunk.contains("/home/")
        || chunk.contains("/Users/")
        || chunk.contains("\\Users\\")
        || chunk.contains("file:")
}

/// `line` with each quoted run, quotes and all, replaced by [`REMOVED`]. A quote that is never
/// closed takes the rest of the line with it. An apostrophe inside a word is not a quote.
fn without_quoted(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let after_word = at > 0 && chars[at - 1].is_alphanumeric();
        let close = match c {
            '"' => Some('"'),
            '`' => Some('`'),
            '“' => Some('”'),
            '„' => Some('“'),
            '«' => Some('»'),
            '\'' if !after_word => Some('\''),
            '‘' if !after_word => Some('’'),
            _ => None,
        };
        let Some(close) = close else {
            out.push(c);
            at += 1;
            continue;
        };
        at += 1;
        while let Some(&inside) = chars.get(at) {
            at += 1;
            if inside == '\\' {
                at += 1;
                continue;
            }
            // An apostrophe within the quoted words does not close them.
            let apostrophe = matches!(close, '\'' | '’')
                && chars.get(at).is_some_and(|next| next.is_alphanumeric());
            if inside == close && !apostrophe {
                break;
            }
        }
        out.push(' ');
        out.push_str(REMOVED);
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests;
