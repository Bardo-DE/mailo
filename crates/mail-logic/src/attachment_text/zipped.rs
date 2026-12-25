//! The documents that are a zip of XML: Office's and OpenDocument.
//!
//! The XML is read as a stream of events, so nothing is built from it, and no entity a file
//! declares is ever expanded.

use std::io::{Cursor, Read};

use quick_xml::Reader;
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

use super::{Kind, Limits, Out, Unread};

/// Which elements of one part hold its words.
struct Rules {
    /// Text is taken inside these, by local name.
    holds: &'static [&'static str],
    /// A word ends where one of these does, or stands empty.
    ends: &'static [&'static str],
}

/// Word and PowerPoint: runs of one word are side by side, a paragraph ends it.
const RUNS: Rules = Rules {
    holds: &["t"],
    ends: &["p", "tab", "br", "cr"],
};
/// The strings a workbook's cells share, one `si` each.
const SHARED: Rules = Rules {
    holds: &["t"],
    ends: &["si"],
};
/// One sheet: a cell's inline string, or its value.
const SHEET: Rules = Rules {
    holds: &["t", "v"],
    ends: &["c"],
};
const OPEN_DOCUMENT: Rules = Rules {
    holds: &["body"],
    ends: &["p", "h", "table-cell", "s", "tab", "line-break"],
};

/// The rules the entry called `name` is read by, or `None` for one that holds no words.
fn rules_for(kind: Kind, name: &str) -> Option<&'static Rules> {
    let xml = |prefix: &str| name.starts_with(prefix) && name.ends_with(".xml");
    match kind {
        Kind::Word => [
            "word/document",
            "word/header",
            "word/footer",
            "word/footnotes",
            "word/endnotes",
            "word/comments",
        ]
        .into_iter()
        .any(xml)
        .then_some(&RUNS),
        Kind::Slides => (xml("ppt/slides/slide") || xml("ppt/notesSlides/")).then_some(&RUNS),
        Kind::Excel if xml("xl/sharedStrings") => Some(&SHARED),
        Kind::Excel => xml("xl/worksheets/").then_some(&SHEET),
        Kind::OpenDocument => (name == "content.xml").then_some(&OPEN_DOCUMENT),
        Kind::Pdf | Kind::Rtf | Kind::Plain | Kind::Html => None,
    }
}

pub(super) fn read(kind: Kind, bytes: &[u8], limits: &Limits, out: &mut Out) -> Result<(), Unread> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Unread::Damaged)?;
    if archive.len() > limits.entries {
        return Err(Unread::TooBig);
    }
    let mut parts: Vec<(String, &Rules)> = archive
        .file_names()
        // A name that does not decode is not one of a document's parts.
        .filter_map(Result::ok)
        .filter_map(|name| rules_for(kind, &name).map(|rules| (name.into_owned(), rules)))
        .collect();
    if parts.is_empty() {
        return Err(Unread::Damaged);
    }
    parts.sort_by(|a, b| a.0.cmp(&b.0));
    let mut left = limits.unzipped;
    for (name, rules) in parts {
        out.in_time()?;
        let entry = archive.by_name(&name).map_err(|_| Unread::Damaged)?;
        // Counted as it inflates: the size an entry claims is the sender's to choose.
        let mut xml = Vec::new();
        entry
            .take(left.saturating_add(1))
            .read_to_end(&mut xml)
            .map_err(|_| Unread::Damaged)?;
        let length = u64::try_from(xml.len()).map_err(|_| Unread::TooBig)?;
        left = left.checked_sub(length).ok_or(Unread::TooBig)?;
        let xml = String::from_utf8(xml).map_err(|_| Unread::Damaged)?;
        walk(&xml, rules, limits, out)?;
        out.end_word()?;
    }
    Ok(())
}

fn walk(xml: &str, rules: &Rules, limits: &Limits, out: &mut Out) -> Result<(), Unread> {
    let mut reader = Reader::from_str(xml);
    let mut depth = 0usize;
    // How many elements that hold text are open.
    let mut holding = 0usize;
    // Inside a cell whose value is a place in the shared strings, not a word.
    let mut shared = false;
    let mut seen = 0u32;
    loop {
        seen = seen.wrapping_add(1);
        if seen.is_multiple_of(1024) {
            out.in_time()?;
        }
        let taken = holding > 0 && !shared;
        match reader.read_event().map_err(|_| Unread::Damaged)? {
            Event::Start(element) => {
                depth += 1;
                if depth > limits.depth {
                    return Err(Unread::TooBig);
                }
                let name = element.local_name();
                if rules.holds.contains(&name.as_ref()) {
                    holding += 1;
                }
                if name.as_ref() == "c" {
                    shared = is_shared(&element);
                }
            }
            Event::End(element) => {
                depth = depth.saturating_sub(1);
                let name = element.local_name();
                if rules.holds.contains(&name.as_ref()) {
                    holding = holding.saturating_sub(1);
                }
                if rules.ends.contains(&name.as_ref()) {
                    out.end_word()?;
                }
                if name.as_ref() == "c" {
                    shared = false;
                }
            }
            Event::Empty(element) => {
                if rules.ends.contains(&element.local_name().as_ref()) {
                    out.end_word()?;
                }
            }
            Event::Text(text) if taken => out.push(&text.xml10_content())?,
            Event::CData(data) if taken => out.push(&data.into_inner())?,
            Event::GeneralRef(entity) if taken => {
                if let Some(ch) = entity.resolve_char_ref().map_err(|_| Unread::Damaged)? {
                    out.push(ch.encode_utf8(&mut [0; 4]))?;
                } else if let Some(known) = resolve_xml_entity(&entity) {
                    out.push(known)?;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    // An element left open is a part cut short.
    if depth == 0 {
        Ok(())
    } else {
        Err(Unread::Damaged)
    }
}

/// Whether a sheet's cell holds a shared string's number (`t="s"`).
fn is_shared(cell: &BytesStart<'_>) -> bool {
    matches!(cell.try_get_attribute("t"), Ok(Some(kind)) if kind.value == "s")
}
