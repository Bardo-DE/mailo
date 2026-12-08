//! One-time codes: the verification or sign-in code a message carries, found so the reader
//! can offer it for copying.
//!
//! [`code`] is a pure function of a subject and a plain body, and a guess, so it guesses
//! narrowly. A code is four to eight digits standing alone, or a short upper-case group joined
//! by a hyphen (`G-123456`, `ABC-DEF`), and it counts only near a word that says what it is —
//! "code", "verification", "one-time", "sign-in", 验证码, 認証コード, Bestätigungscode, código —
//! after it by a line or so, or just before it ("123456 is your code"). Whatever else a message
//! numbers is ruled out by what stands around it: a year, a price beside its currency, a date or
//! a time or a telephone number whose digits run on past a separator, a number labelled as an
//! order, an account or a ticket, and anything inside a link. A promo code, a postcode and an
//! error code are codes of another kind, and the word "code" beside them is not taken as a
//! keyword.
//!
//! The words it goes by are `otp.toml`'s, read through `otp_words`. Reading a stored message's
//! text for it is `mail-core`'s (`message::looks`).

use crate::otp_words::{Bound, words};

/// How much of a body is read for a code. One sits near the top of the message it is for, and a
/// long newsletter is not read to the end for a number.
const READ: usize = 4000;

/// How far after its keyword a code may start, in characters: the rest of the sentence, a
/// colon and a blank line.
const AFTER: usize = 80;

/// How far before its keyword a code may end: "482913 is your verification code".
const BEFORE: usize = 40;

/// The code in a message with this `subject` and plain `body`, if it carries one.
pub fn code(subject: &str, body: &str) -> Option<String> {
    let mut text: String = subject.to_owned();
    text.push('\n');
    text.extend(body.chars().take(READ));
    let text = Text::new(&text);
    let keywords = text.keywords();
    let candidates: Vec<Span> = text
        .candidates()
        .into_iter()
        .filter(|c| !keywords.iter().any(|k| c.start < k.end && k.start < c.end))
        .collect();
    keywords.iter().find_map(|keyword| {
        let after = candidates
            .iter()
            .find(|c| c.start >= keyword.end && c.start - keyword.end <= AFTER);
        let before = || {
            candidates
                .iter()
                .rev()
                .find(|c| c.end <= keyword.start && keyword.start - c.end <= BEFORE)
        };
        after.or_else(before).map(|c| text.slice(c))
    })
}

/// A stretch of the text, in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: usize,
    end: usize,
}

/// The text, one character at a time, as written and folded to lower case at the same places.
struct Text {
    chars: Vec<char>,
    lower: Vec<char>,
}

impl Text {
    /// `text`, with full-width digits, letters and hyphens (`１２３４`) read as the ASCII they
    /// stand for and every kind of space as a space.
    fn new(text: &str) -> Text {
        let chars: Vec<char> = text.chars().map(narrow).collect();
        // One character for one, so a place in one is the same place in the other.
        let lower = chars
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect();
        Text { chars, lower }
    }

    fn slice(&self, span: &Span) -> String {
        self.chars[span.start..span.end].iter().collect()
    }

    fn at(&self, i: usize) -> Option<char> {
        self.chars.get(i).copied()
    }

    /// The character before `i`, if there is one.
    fn before(&self, i: usize) -> Option<char> {
        i.checked_sub(1).and_then(|i| self.at(i))
    }

    /// Whether the lower-cased text at `i` reads `word`.
    fn reads(&self, i: usize, word: &[char]) -> bool {
        self.lower.get(i..i + word.len()) == Some(word)
    }

    /// Every keyword in the text, in order, but the ones that name a code of another kind.
    fn keywords(&self) -> Vec<Span> {
        let keywords: Vec<(Vec<char>, Bound, bool)> = words()
            .keywords
            .iter()
            .map(|k| (k.word.chars().collect(), k.bound, k.names_code))
            .collect();
        let mut found: Vec<Span> = Vec::new();
        for i in 0..self.lower.len() {
            for (word, bound, names_code) in &keywords {
                if !self.reads(i, word) {
                    continue;
                }
                let end = i + word.len();
                let letter = |at: usize| self.at(at).is_some_and(char::is_alphabetic);
                let starts = !self.before(i).is_some_and(char::is_alphabetic);
                let ends = !letter(end) || (self.at(end) == Some('s') && !letter(end + 1));
                let sits = match bound {
                    Bound::Anywhere => true,
                    Bound::Start => starts,
                    Bound::Both => starts && ends,
                };
                if sits && !(*names_code && self.other_code(i, end)) {
                    found.push(Span { start: i, end });
                }
            }
        }
        found.sort_by_key(|span| span.start);
        found
    }

    /// Whether the "code" at `start..end` is a code of another kind: a promo code, a code
    /// postal.
    fn other_code(&self, start: usize, end: usize) -> bool {
        let words = words();
        let before = self.words_before(start, 1);
        let after = self.words_after(end, 2);
        before.iter().any(|w| words.not_before_code(w))
            || after.first().is_some_and(|w| words.not_after_code(w))
            || words.not_after_code(&after.join(" "))
    }

    /// Up to `n` words before `i`, nearest first, in lower case. A word here is a run of
    /// letters; what lies between them (spaces, a colon, a `#`) is passed over.
    fn words_before(&self, i: usize, n: usize) -> Vec<String> {
        let mut out = Vec::new();
        let mut at = i;
        while out.len() < n {
            while at > 0 && !self.lower[at - 1].is_alphanumeric() {
                if self.lower[at - 1] == '\n' {
                    return out;
                }
                at -= 1;
            }
            let end = at;
            while at > 0 && self.lower[at - 1].is_alphanumeric() {
                at -= 1;
            }
            if at == end {
                break;
            }
            out.push(self.lower[at..end].iter().collect());
        }
        out
    }

    /// Up to `n` words after `i`, in order, in lower case.
    fn words_after(&self, i: usize, n: usize) -> Vec<String> {
        let mut out = Vec::new();
        let mut at = i;
        let len = self.lower.len();
        while out.len() < n {
            while at < len && !self.lower[at].is_alphanumeric() {
                if self.lower[at] == '\n' {
                    return out;
                }
                at += 1;
            }
            let start = at;
            while at < len && self.lower[at].is_alphanumeric() {
                at += 1;
            }
            if at == start {
                break;
            }
            out.push(self.lower[start..at].iter().collect());
        }
        out
    }

    /// Every stretch that could be a code, by its shape and what stands around it, in order.
    fn candidates(&self) -> Vec<Span> {
        let mut out = Vec::new();
        let len = self.chars.len();
        let mut i = 0;
        while i < len {
            if !self.chars[i].is_ascii_alphanumeric() {
                i += 1;
                continue;
            }
            let start = i;
            while i < len && self.chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let first = Span { start, end: i };
            // A group joined by a hyphen: `G-123456`.
            if self.at(i) == Some('-') && self.at(i + 1).is_some_and(|c| c.is_ascii_alphanumeric())
            {
                let mut j = i + 1;
                while j < len && self.chars[j].is_ascii_alphanumeric() {
                    j += 1;
                }
                let second = Span {
                    start: i + 1,
                    end: j,
                };
                if self.grouped(first, second) {
                    out.push(Span { start, end: j });
                }
                i = j;
                continue;
            }
            if self.digits(first) {
                out.push(first);
            }
        }
        out
    }

    /// Whether `first-second` is a code written in two groups: upper-case letters and digits,
    /// a short first group and a longer second one, standing alone. Two groups of letters alone
    /// are a code only at three letters or more each, so `E-MAIL` and `SIGN-IN` are words.
    fn grouped(&self, first: Span, second: Span) -> bool {
        let group = |span: Span| -> Option<(usize, bool)> {
            let chars = &self.chars[span.start..span.end];
            chars
                .iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                .then(|| (chars.len(), chars.iter().any(char::is_ascii_digit)))
        };
        let (Some((a, a_digits)), Some((b, b_digits))) = (group(first), group(second)) else {
            return false;
        };
        let letters = self.chars[first.start..second.end]
            .iter()
            .any(char::is_ascii_uppercase);
        let shaped = (1..=4).contains(&a) && (3..=8).contains(&b) && letters;
        let worded = a_digits || b_digits || a >= 3;
        let alone = !self
            .before(first.start)
            .is_some_and(|c| c == '-' || c.is_alphanumeric())
            && !self
                .at(second.end)
                .is_some_and(|c| c == '-' || c.is_alphanumeric());
        shaped && worded && alone && self.free(first.start, second.end)
    }

    /// Whether the run at `span` is a code's digits: four to eight of them, and nothing around
    /// them that makes them a year, a price, a date, a time, a telephone number or a number
    /// labelled as something else.
    fn digits(&self, span: Span) -> bool {
        let run = &self.chars[span.start..span.end];
        if !(4..=8).contains(&run.len()) || !run.iter().all(char::is_ascii_digit) {
            return false;
        }
        let digit = |i: Option<char>| i.is_some_and(|c| c.is_ascii_digit());
        // A year.
        let value: String = run.iter().collect();
        if run.len() == 4
            && value
                .parse::<u32>()
                .is_ok_and(|y| (1900..=2099).contains(&y))
        {
            return false;
        }
        // Digits that run on past a separator or a single space: a date, a time, a price with
        // its cents, a telephone number in groups.
        let joins = |c: Option<char>| matches!(c, Some('.' | ',' | ':' | '/' | '-' | ' '));
        let before = self.before(span.start);
        let before2 = span.start.checked_sub(2).and_then(|i| self.at(i));
        let after = self.at(span.end);
        let after2 = self.at(span.end + 1);
        if (joins(before) && digit(before2)) || (joins(after) && digit(after2)) {
            return false;
        }
        // Part of a hyphenated word: `COVID-1919`.
        if before == Some('-') && before2.is_some_and(char::is_alphanumeric) {
            return false;
        }
        // A price, a telephone number's country code or area code, a number marked as one.
        let near_before = self.chars[..span.start]
            .iter()
            .rev()
            .find(|c| **c != ' ')
            .copied();
        let near_after = self.chars[span.end..].iter().find(|c| **c != ' ').copied();
        if near_before.is_some_and(|c| words().currency(c) || matches!(c, '#' | '+' | '('))
            || near_after.is_some_and(|c| words().currency(c) || c == ')')
        {
            return false;
        }
        // Labelled as an order, an account, a ticket.
        if self
            .words_before(span.start, 2)
            .iter()
            .any(|w| words().label(w) || words().amount_before(w))
        {
            return false;
        }
        let close: String = self.chars[span.start.saturating_sub(6)..span.start]
            .iter()
            .collect();
        if words().cjk_label_in(&close) {
            return false;
        }
        if self
            .words_after(span.end, 1)
            .first()
            .is_some_and(|w| words().amount_after(w))
        {
            return false;
        }
        self.free(span.start, span.end)
    }

    /// Whether `start..end` is outside a link, an address and a query: the run of text it
    /// stands in, between spaces, has no `/`, `=`, `@`, `&` or `?`.
    fn free(&self, start: usize, end: usize) -> bool {
        let mut from = start;
        while from > 0 && !self.chars[from - 1].is_whitespace() {
            from -= 1;
        }
        let mut to = end;
        while to < self.chars.len() && !self.chars[to].is_whitespace() {
            to += 1;
        }
        !self.chars[from..to]
            .iter()
            .any(|c| matches!(c, '/' | '=' | '@' | '&' | '?'))
    }
}

/// `c`, read as the ASCII it stands for where it is a full-width digit, letter or hyphen, and as
/// a space where it is any kind of space. Full-width punctuation stays as it is: `，` after a
/// code ends a clause, where `,` after a number would be its thousands.
fn narrow(c: char) -> char {
    match c {
        '\u{FF0D}'
        | '\u{FF10}'..='\u{FF19}'
        | '\u{FF21}'..='\u{FF3A}'
        | '\u{FF41}'..='\u{FF5A}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        '\n' => '\n',
        c if c.is_whitespace() => ' ',
        c => c,
    }
}

#[cfg(test)]
#[path = "otp_tests.rs"]
mod tests;
