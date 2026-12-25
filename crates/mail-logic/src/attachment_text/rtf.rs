//! RTF: its text runs, without the control words and the groups that are not the document.

use encoding_rs::WINDOWS_1252;

use super::{Limits, Out, Unread};

/// What a group opens with and closes back to.
#[derive(Debug, Clone, Copy)]
struct Group {
    /// Inside a destination that holds no text of the document.
    skipped: bool,
    /// How many characters after a `\u` are its stand-in for readers without Unicode.
    fallback: u32,
}

/// The destinations whose text is the file's furniture.
const FURNITURE: [&str; 12] = [
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "themedata",
    "listtable",
    "listoverridetable",
    "rsidtbl",
    "datafield",
    "fldinst",
];

pub(super) fn read(bytes: &[u8], limits: &Limits, out: &mut Out) -> Result<(), Unread> {
    if !bytes.starts_with(b"{\\rtf") {
        return Err(Unread::Damaged);
    }
    let mut open: Vec<Group> = Vec::new();
    let mut group = Group {
        skipped: false,
        fallback: 1,
    };
    // Stand-in characters still to pass over.
    let mut standing_in = 0u32;
    // The first half of a character outside the Basic Multilingual Plane.
    let mut high: Option<u16> = None;
    let mut at = 0usize;
    let mut seen = 0u32;
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        seen = seen.wrapping_add(1);
        if seen.is_multiple_of(4096) {
            out.in_time()?;
        }
        let literal = match byte {
            b'{' => {
                if open.len() >= limits.depth {
                    return Err(Unread::TooBig);
                }
                open.push(group);
                continue;
            }
            b'}' => {
                group = open.pop().ok_or(Unread::Damaged)?;
                if open.is_empty() {
                    return Ok(());
                }
                continue;
            }
            b'\r' | b'\n' => continue,
            b'\\' => {
                let &next = bytes.get(at).ok_or(Unread::Damaged)?;
                if next.is_ascii_alphabetic() {
                    let (word, number) = control(bytes, &mut at);
                    match word {
                        "par" | "line" | "tab" | "cell" | "row" | "sect" | "page" => {
                            out.end_word()?;
                        }
                        "uc" => group.fallback = number.and_then(to_count).unwrap_or(1), // one is RTF's default
                        "u" => {
                            // Written as a signed 16-bit number.
                            let unit =
                                number.map(|n| (n & 0xFFFF) as u16).ok_or(Unread::Damaged)?;
                            standing_in = group.fallback;
                            if (0xD800..0xDC00).contains(&unit) {
                                high = Some(unit);
                            } else if !group.skipped {
                                let units = high.take().into_iter().chain([unit]);
                                for ch in char::decode_utf16(units).flatten() {
                                    out.push(ch.encode_utf8(&mut [0; 4]))?;
                                }
                            }
                        }
                        "bin" => {
                            let length = number.and_then(to_count).ok_or(Unread::Damaged)?;
                            // A count past the file ends it, as a cut file does.
                            at = at.saturating_add(usize::try_from(length).unwrap_or(usize::MAX));
                        }
                        word if FURNITURE.contains(&word) => group.skipped = true,
                        _ => {}
                    }
                    continue;
                }
                at += 1;
                match next {
                    b'\'' => {
                        let hex = bytes.get(at..at + 2).ok_or(Unread::Damaged)?;
                        at += 2;
                        let hex = std::str::from_utf8(hex).map_err(|_| Unread::Damaged)?;
                        u8::from_str_radix(hex, 16).map_err(|_| Unread::Damaged)?
                    }
                    b'\\' | b'{' | b'}' => next,
                    b'*' => {
                        group.skipped = true;
                        continue;
                    }
                    b'~' | b'\r' | b'\n' => {
                        out.end_word()?;
                        continue;
                    }
                    _ => continue,
                }
            }
            other => other,
        };
        if standing_in > 0 {
            standing_in -= 1;
        } else if !group.skipped {
            out.push(&WINDOWS_1252.decode_without_bom_handling(&[literal]).0)?;
        }
    }
    // The group the file opened with never closed.
    Err(Unread::Damaged)
}

/// The control word at `at`, and its number, leaving `at` past both and the one space that may
/// end them.
fn control<'a>(bytes: &'a [u8], at: &mut usize) -> (&'a str, Option<i64>) {
    let run = |from: usize, wanted: fn(&u8) -> bool| {
        from + bytes[from..].iter().take_while(|b| wanted(b)).count()
    };
    let start = *at;
    let end = run(start, u8::is_ascii_alphabetic);
    // ASCII letters are UTF-8.
    let word = std::str::from_utf8(&bytes[start..end]).unwrap_or_default();
    let sign = usize::from(bytes.get(end) == Some(&b'-'));
    let past = run(end + sign, u8::is_ascii_digit);
    // ASCII digits are UTF-8.
    let digits = std::str::from_utf8(&bytes[end..past]).unwrap_or_default();
    // A lone `-` or too many digits is no number.
    let number = digits.parse().ok();
    *at = past + usize::from(bytes.get(past) == Some(&b' '));
    (word, number)
}

fn to_count(number: i64) -> Option<u32> {
    // a negative count is none
    u32::try_from(number).ok()
}
