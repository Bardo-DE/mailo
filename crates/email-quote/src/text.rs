//! The quoted tail of plain text.

use crate::{Limits, attribution};
use std::ops::Range;

/// Whether `line` is Outlook's divider over the message it quotes.
fn outlook_divider(line: &str) -> bool {
    let line = line.trim();
    let inner = line.trim_matches('-').trim();
    line.starts_with("--") && line.ends_with("--") && inner.eq_ignore_ascii_case("original message")
}

pub(crate) fn tail(text: &str, limits: &Limits) -> Option<Range<usize>> {
    if text.len() > limits.max_input {
        return None;
    }
    let lines: Vec<(usize, &str)> = text
        .split_inclusive('\n')
        .scan(0, |at, line| {
            let start = *at;
            *at += line.len();
            Some((start, line))
        })
        .collect();
    let blank = |line: &str| line.trim().is_empty();
    let quoted = |line: &str| line.trim_start().starts_with('>');
    let written_above = |index: usize| {
        lines
            .get(..index)
            .is_some_and(|above| above.iter().any(|(_, line)| !blank(line)))
    };

    // A run of `>` lines at the end.
    let mut first = lines.len();
    let mut any = false;
    for (index, (_, line)) in lines.iter().enumerate().rev() {
        if quoted(line) {
            first = index;
            any = true;
        } else if !blank(line) {
            break;
        }
    }
    let marked = any.then(|| {
        // The line or two that introduce it ("On Mon, 3 Jun 2026, Ada Lovelace\n<ada@x> wrote:").
        let mut above = first;
        while above > 0 && lines.get(above - 1).is_some_and(|(_, line)| blank(line)) {
            above -= 1;
        }
        let Some(one) = above.checked_sub(1) else {
            return first;
        };
        let Some((_, line)) = lines.get(one) else {
            return first;
        };
        if !attribution::is_attribution(line) {
            return first;
        }
        // A client that wraps the line leaves its first half above, unfinished (no full stop,
        // no colon, as "On Mon, 3 Jun 2026 at 10:00, Ada Lovelace" is), and the second half
        // starts mid-sentence: with the address's `<`, or a small letter.
        let continues = line
            .trim_start()
            .starts_with(|c: char| c == '<' || c.is_lowercase());
        let wrapped = continues
            && one
                .checked_sub(1)
                .and_then(|before| lines.get(before))
                .is_some_and(|(_, half)| {
                    let half = half.trim();
                    !half.is_empty() && !half.ends_with(['.', '!', '?', ':', '：'])
                });
        if wrapped { one - 1 } else { one }
    });
    let divider = lines.iter().position(|(_, line)| outlook_divider(line));
    let start = match (marked, divider) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    if !written_above(start) {
        return None;
    }
    let (at, _) = lines.get(start)?;
    Some(*at..text.len())
}
