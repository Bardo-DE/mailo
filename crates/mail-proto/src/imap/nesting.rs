//! How deep the parentheses of a response go, counted before `imap-proto` reads it: its grammar
//! for a `BODYSTRUCTURE` and its body extensions recurses once for each `(` with no limit, so a
//! response nested far enough would overflow the stack.

/// The deepest a response may nest. A `FETCH` of a structure is one level for its list and one
/// or two for each part inside a part, which real mail does a handful of times; at this depth the
/// parser still fits a 2 MiB thread.
pub(super) const MAX_DEPTH: usize = 48;

/// The count over a response's bytes as they arrive: each byte is looked at once, however many
/// reads the response takes.
///
/// The count is never below the parser's own. A quoted string may hide a `)` from it, but the
/// parser also reads a `"` as an ordinary byte in an attribute it does not know, so both readings
/// are followed and the deeper one kept. A literal is stepped over only at the depth where
/// message bytes arrive; deeper down its bytes are counted like any others.
#[derive(Debug, Default)]
pub(super) struct Nesting {
    /// Bytes of the response already counted.
    scanned: usize,
    /// The depth reading every byte since the last quoted string as syntax.
    depth: usize,
    /// While a quoted string may be open: the depth it opened at, and whether a `\` is pending.
    quoted: Option<(usize, bool)>,
    /// Bytes of a literal still to step over.
    literal: usize,
    too_deep: bool,
}

impl Nesting {
    /// Count what `response` has gained since the last call, and say whether it has at any point
    /// gone past [`MAX_DEPTH`]. `response` is the same response each time, only longer, until the
    /// count is replaced by a new one.
    pub(super) fn too_deep(&mut self, response: &[u8]) -> bool {
        while !self.too_deep && self.scanned < response.len() {
            let at = self.scanned;
            if self.literal > 0 {
                let step = self.literal.min(response.len() - at);
                self.literal -= step;
                self.scanned += step;
                continue;
            }
            self.scanned += 1;
            let byte = response[at];
            let opens_here = at > 0 && matches!(response[at - 1], b' ' | b'(');
            match self.quoted {
                Some((depth, true)) => self.quoted = Some((depth, false)),
                Some((depth, false)) if byte == b'\\' => self.quoted = Some((depth, true)),
                Some((depth, false)) if byte == b'"' => {
                    self.depth = self.depth.max(depth);
                    self.quoted = None;
                }
                _ => {}
            }
            match byte {
                b'"' if opens_here && self.quoted.is_none() => {
                    self.quoted = Some((self.depth, false));
                }
                b'(' => {
                    self.depth += 1;
                    self.too_deep = self.depth > MAX_DEPTH;
                }
                b')' => self.depth = self.depth.saturating_sub(1),
                b'\n' => {
                    // No quoted string holds a line break.
                    self.quoted = None;
                    if self.depth <= 1 {
                        self.literal = announced(&response[..=at]);
                    }
                }
                _ => {}
            }
        }
        self.too_deep
    }
}

/// The length of the literal the line at the end of `read` announces, or 0.
fn announced(read: &[u8]) -> usize {
    let Some(head) = read.strip_suffix(b"}\r\n") else {
        return 0;
    };
    let digits = head.iter().rev().take_while(|b| b.is_ascii_digit()).count();
    let (before, digits) = head.split_at(head.len() - digits);
    if !(before.ends_with(b" {") || before.ends_with(b"({")) {
        return 0;
    }
    // No digits, or more than a length can be: not a literal, so nothing is stepped over.
    let length = std::str::from_utf8(digits).map(str::parse);
    match length {
        Ok(Ok(length)) => length,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deep(response: &[u8]) -> bool {
        Nesting::default().too_deep(response)
    }

    #[test]
    fn what_counts_towards_the_depth() {
        let open = "(".repeat(MAX_DEPTH + 1);
        let at_limit = "(".repeat(MAX_DEPTH);
        let cases = [
            ("at the limit", at_limit.clone(), false),
            ("past it", open.clone(), true),
            ("siblings", "(\"a\" \"b\")".repeat(500), false),
            (
                "a message's bytes",
                format!("* 1 FETCH (BODY[] {{{}}}\r\n{open})\r\n", open.len()),
                false,
            ),
            (
                "a quote in an unknown attribute hides nothing",
                format!("* 1 FETCH (FOO a(\"x BODYSTRUCTURE {open}\")\r\n"),
                true,
            ),
            (
                "nor does a literal inside its group",
                format!("* 1 FETCH (FOO (x {{999}}\r\n) BODYSTRUCTURE {open}"),
                true,
            ),
            (
                "quoted closers do not lower it",
                format!("* 1 FETCH {}", "(\"))))\" ".repeat(MAX_DEPTH + 1)),
                true,
            ),
        ];
        for (case, response, want) in cases {
            assert_eq!(deep(response.as_bytes()), want, "{case}");
        }
    }

    #[test]
    fn a_response_counted_in_pieces_is_counted_as_one() {
        let response = format!(
            "* 1 FETCH (BODY[] {{3}}\r\n((( X (\"a\\\"(\" {}",
            "(".repeat(MAX_DEPTH - 2)
        );
        let bytes = response.as_bytes();
        let mut nesting = Nesting::default();
        for end in 1..=bytes.len() {
            assert_eq!(
                nesting.too_deep(&bytes[..end]),
                deep(&bytes[..end]),
                "{end}"
            );
        }
    }
}
