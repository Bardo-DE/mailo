//! A message's long base64 parts, cut out of it and put back. A part is cut only where encoding
//! its decoded bytes again gives back the very text cut out, so a message put back is the
//! message as put, byte for byte, and a signature over it still holds.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mail_parser::{Encoding, MessageParser};

/// A part's encoded text shorter than this stays in its message: below it, what a blob of its
/// own costs (a row, and a file once large) outweighs what sharing it saves.
const PART_MIN: usize = 4096;

/// How a part's base64 is laid out in lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Form {
    /// Characters in every line but the last.
    pub width: usize,
    /// Lines end in CRLF, else in LF.
    pub crlf: bool,
    /// The last line is ended too.
    pub tail: bool,
}

/// One part cut out: where its text was in the bytes left, its decoded bytes and how they were
/// written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Cut {
    pub at: usize,
    pub part: Vec<u8>,
    pub form: Form,
}

/// `bytes` read as a message, without the text of each long base64 part that encodes again to
/// itself, and those parts: `None` when no part is cut. The bytes left and the cuts put back with
/// [`join`] are `bytes`.
pub(super) fn split(bytes: &[u8]) -> Option<(Vec<u8>, Vec<Cut>)> {
    let message = MessageParser::default().parse(bytes)?;
    let start = bytes.as_ptr() as usize;
    // (where the text starts in `bytes`, its length, the part, its form), in order
    let found: Vec<(usize, usize, Vec<u8>, Form)> = message
        .parts()
        .filter(|part| !part.is_multipart() && part.encoding() == Encoding::Base64)
        .filter_map(|part| {
            let text = part.raw_body();
            let offset = (text.as_ptr() as usize).checked_sub(start)?;
            let inside = text.len() >= PART_MIN && offset + text.len() <= bytes.len();
            let form = inside.then(|| form_of(text)).flatten()?;
            let decoded = part.decoded().into_owned();
            (encoded(&decoded, form) == text).then_some((offset, text.len(), decoded, form))
        })
        .collect();
    // Each cut ends before the next begins; one that does not is left in.
    let (cuts, _) = found.into_iter().fold(
        (Vec::new(), 0usize),
        |(mut cuts, free), (offset, length, part, form)| {
            if offset < free {
                return (cuts, free);
            }
            cuts.push((offset, length, part, form));
            (cuts, offset + length)
        },
    );
    if cuts.is_empty() {
        return None;
    }
    let (left, taken, end) = cuts.into_iter().fold(
        (Vec::with_capacity(bytes.len() / 4), Vec::new(), 0usize),
        |(mut left, mut taken, end), (offset, length, part, form)| {
            left.extend_from_slice(&bytes[end..offset]);
            taken.push(Cut {
                at: left.len(),
                part,
                form,
            });
            (left, taken, offset + length)
        },
    );
    let mut left = left;
    left.extend_from_slice(&bytes[end..]);
    Some((left, taken))
}

/// The bytes left by [`split`] with each `(at, text)` put back, in the order of `at`.
pub(super) fn join(left: &[u8], texts: &[(usize, Vec<u8>)]) -> Option<Vec<u8>> {
    let length = left.len() + texts.iter().map(|(_, text)| text.len()).sum::<usize>();
    let (mut joined, end) = texts.iter().try_fold(
        (Vec::with_capacity(length), 0usize),
        |(mut joined, end), (at, text)| {
            joined.extend_from_slice(left.get(end..*at)?);
            joined.extend_from_slice(text);
            Some((joined, *at))
        },
    )?;
    joined.extend_from_slice(left.get(end..)?);
    Some(joined)
}

/// `part` in base64, laid out as `form` says.
pub(super) fn encoded(part: &[u8], form: Form) -> Vec<u8> {
    let text = STANDARD.encode(part);
    let end: &[u8] = if form.crlf { b"\r\n" } else { b"\n" };
    let lines: Vec<&[u8]> = text.as_bytes().chunks(form.width).collect();
    let mut out = lines.join(end);
    if form.tail {
        out.extend_from_slice(end);
    }
    out
}

/// How `text` is laid out, when its lines are even: every line but the last `width` long, the
/// last no longer, all ending alike.
fn form_of(text: &[u8]) -> Option<Form> {
    let crlf = text.windows(2).any(|pair| pair == b"\r\n");
    let end: &[u8] = if crlf { b"\r\n" } else { b"\n" };
    let tail = text.ends_with(end);
    let body = text.strip_suffix(end).unwrap_or(text);
    // Split at each LF; under CRLF every piece but the last ends in the CR of its line end.
    let pieces: Vec<&[u8]> = body.split(|byte| *byte == b'\n').collect();
    let (last, whole) = pieces.split_last()?;
    let whole: Vec<&[u8]> = whole
        .iter()
        .map(|line| {
            if crlf {
                line.strip_suffix(b"\r")
            } else {
                Some(*line)
            }
        })
        .collect::<Option<_>>()?;
    let width = whole.first().map_or(last.len(), |line| line.len());
    let even = width > 0
        && whole.iter().all(|line| line.len() == width)
        && (1..=width).contains(&last.len());
    even.then_some(Form { width, crlf, tail })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message with one part of `bytes`, its base64 in lines of `width` ending in `end`.
    fn message(bytes: &[u8], width: usize, end: &str) -> Vec<u8> {
        let form = Form {
            width,
            crlf: end == "\r\n",
            tail: true,
        };
        let text = String::from_utf8(encoded(bytes, form)).expect("base64 is ascii");
        [
            "From: Ada <ada@example.test>",
            "Subject: The engine",
            "MIME-Version: 1.0",
            "Content-Type: multipart/mixed; boundary=b",
            "",
            "--b",
            "Content-Type: text/plain",
            "",
            "The notes are attached.",
            "--b",
            "Content-Type: application/octet-stream; name=notes.bin",
            "Content-Transfer-Encoding: base64",
            "",
            &text,
            "--b--",
            "",
        ]
        .join(end)
        .into_bytes()
    }

    fn noise(length: usize) -> Vec<u8> {
        (0..length)
            .map(|n| u8::try_from((n * 7919 + n / 13) % 251).unwrap_or(0))
            .collect()
    }

    fn put_back(left: &[u8], cuts: &[Cut]) -> Vec<u8> {
        let texts: Vec<(usize, Vec<u8>)> = cuts
            .iter()
            .map(|cut| (cut.at, encoded(&cut.part, cut.form)))
            .collect();
        join(left, &texts).expect("the cuts are inside what is left")
    }

    #[test]
    fn a_long_part_is_cut_and_put_back_byte_for_byte() {
        for (width, end) in [(76, "\r\n"), (76, "\n"), (72, "\r\n"), (64, "\n")] {
            let part = noise(20_000);
            let bytes = message(&part, width, end);
            let (left, cuts) = split(&bytes).expect("the part is cut");
            assert_eq!(cuts.len(), 1);
            assert_eq!(cuts[0].part, part);
            assert!(left.len() < 1_000, "{} bytes left", left.len());
            assert_eq!(put_back(&left, &cuts), bytes, "width {width}");
        }
    }

    #[test]
    fn a_short_part_stays_in_its_message() {
        assert_eq!(split(&message(&noise(1_000), 76, "\r\n")), None);
    }

    #[test]
    fn a_part_whose_lines_are_uneven_stays_in_its_message() {
        let bytes = message(&noise(20_000), 76, "\r\n");
        let text = String::from_utf8(bytes).expect("ascii");
        // One line a character short: encoding again cannot give it back.
        let uneven = text.replacen(
            "Transfer-Encoding: base64\r\n\r\n",
            "Transfer-Encoding: base64\r\n\r\nQUFB\r\n",
            1,
        );
        assert_eq!(split(uneven.as_bytes()), None);
    }

    #[test]
    fn what_is_not_a_message_is_not_cut() {
        assert_eq!(split(&noise(50_000)), None);
        assert_eq!(split(b""), None);
    }

    #[test]
    fn a_join_past_what_is_left_is_refused() {
        assert_eq!(join(b"abc", &[(5, b"x".to_vec())]), None);
        assert_eq!(join(b"abc", &[(1, b"x".to_vec())]), Some(b"axbc".to_vec()));
    }
}
