//! A message's header block as bytes: where it ends, its fields, what one is named and says.
//!
//! Callers that must give a message back byte for byte (a redirect's stamp, a signature's
//! covered entity, a header re-decoded from its charset) work on these slices rather than on a
//! parsed tree that has already decoded, re-folded or normalized them away.

/// The header block, and everything from the blank line that ends it (CRLF or a bare LF).
///
/// A message with no blank line is all header, which is what a reader would make of it too.
pub fn split_head(message: &[u8]) -> (&[u8], &[u8]) {
    let mut start = 0;
    while start < message.len() {
        let end = message[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(message.len(), |at| start + at + 1);
        let line = &message[start..end];
        if line == b"\r\n" || line == b"\n" {
            return message.split_at(start);
        }
        start = end;
    }
    (message, &[])
}

/// Each header field, with its continuation lines and line endings, so that concatenating them
/// gives back the block exactly.
pub fn fields(head: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut field_start = 0;
    let mut line_start = 0;
    while line_start < head.len() {
        let line_end = head[line_start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(head.len(), |at| line_start + at + 1);
        // A line that opens with white space continues the field above it (RFC 5322 §2.2.3).
        let continues = matches!(head[line_start], b' ' | b'\t');
        if !continues && line_start > field_start {
            out.push(&head[field_start..line_start]);
            field_start = line_start;
        }
        line_start = line_end;
    }
    if field_start < head.len() {
        out.push(&head[field_start..]);
    }
    out
}

/// A field's name, without the space some senders put before the colon; `None` for a line with
/// no colon, which names nothing.
pub fn name(field: &[u8]) -> Option<&[u8]> {
    let colon = field.iter().position(|&b| b == b':')?;
    Some(field[..colon].trim_ascii())
}

/// [`name`], or the whole line when it has no colon, so that a caller comparing it to a known
/// name never matches by accident and never panics.
pub fn field_name(field: &[u8]) -> &[u8] {
    name(field).unwrap_or_else(|| field.trim_ascii())
}

/// Whether `field` is named `name`, compared whole and without regard to case.
pub fn is_named(field: &[u8], name: &str) -> bool {
    field_name(field).eq_ignore_ascii_case(name.as_bytes())
}

/// A field's value, continuation lines joined, trimmed.
pub fn value(field: &[u8]) -> String {
    let colon = field.iter().position(|&b| b == b':').map_or(0, |at| at + 1);
    let unfolded: Vec<u8> = field[colon..]
        .iter()
        .copied()
        .filter(|&b| b != b'\r' && b != b'\n')
        .collect();
    String::from_utf8_lossy(&unfolded).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_block_ends_at_the_blank_line() {
        let (head, rest) = split_head(b"A: 1\r\n\r\nbody");
        assert_eq!((head, rest), (&b"A: 1\r\n"[..], &b"\r\nbody"[..]));
        assert_eq!(split_head(b"A: 1\n\nbody").0, b"A: 1\n");
        assert_eq!(split_head(b"A: 1\r\n"), (&b"A: 1\r\n"[..], &b""[..]));
    }

    #[test]
    fn fields_reassemble_to_the_block() {
        let head = b"A: 1\r\nB: 2\r\n  more\r\n\tand more\r\nC: 3";
        let split = fields(head);
        assert_eq!(split.len(), 3);
        assert_eq!(split.concat(), head.to_vec());
    }

    #[test]
    fn a_name_is_what_comes_before_the_colon() {
        assert_eq!(name(b"Date : x\r\n"), Some(&b"Date"[..]));
        assert_eq!(name(b"Date\r\n"), None);
        assert_eq!(field_name(b"Date\r\n"), b"Date");
        assert!(is_named(b"subject: hi\r\n", "Subject"));
        assert!(!is_named(b"X-Subject: hi\r\n", "Subject"));
    }

    #[test]
    fn a_value_is_unfolded_and_trimmed() {
        assert_eq!(value(b"Subject: one\r\n two\r\n"), "one two");
    }
}
