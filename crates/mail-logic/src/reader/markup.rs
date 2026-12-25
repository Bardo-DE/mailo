//! The start tags of an HTML text, read and rewritten one at a time, everything else kept byte
//! for byte: what the frame's markup steps (`anchors`, `missing`) share. Not a parser: what a
//! comment or a raw-text element (`<style>`, `<script>`) holds is stepped over, and nothing is
//! said about how the tags nest.

/// One start tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tag {
    /// Its name, lowercase.
    name: String,
    /// Its attributes in order: the name lowercase, the value as written (its character
    /// references undecoded), `None` for a bare name.
    attrs: Vec<(String, Option<String>)>,
    /// Whether it was written `<…/>`.
    closed: bool,
}

impl Tag {
    pub(crate) fn new(name: &str) -> Self {
        Tag {
            name: name.to_owned(),
            attrs: Vec::new(),
            closed: false,
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The first `name` attribute's value, as written; empty for a bare name.
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(held, _)| held == name)
            // a bare name has an empty value
            .map(|(_, value)| value.as_deref().unwrap_or(""))
    }

    /// Give `name` the value `value`, which is written as it stands between double quotes.
    pub(crate) fn set(&mut self, name: &str, value: &str) {
        let value = Some(value.to_owned());
        match self.attrs.iter_mut().find(|(held, _)| held == name) {
            Some((_, held)) => *held = value,
            None => self.attrs.push((name.to_owned(), value)),
        }
    }

    pub(crate) fn remove(&mut self, name: &str) {
        self.attrs.retain(|(held, _)| held != name);
    }

    /// The tag written out.
    pub(crate) fn written(&self) -> String {
        let mut out = format!("<{}", self.name);
        for (name, value) in &self.attrs {
            out.push(' ');
            out.push_str(name);
            if let Some(value) = value {
                out.push_str("=\"");
                out.push_str(&value.replace('"', "&quot;"));
                out.push('"');
            }
        }
        out.push_str(if self.closed { "/>" } else { ">" });
        out
    }
}

/// The elements whose content is text, not markup.
const RAW: [&str; 7] = [
    "script", "style", "textarea", "title", "xmp", "noscript", "iframe",
];

/// `html` with each start tag that `change` answers for written as it answers, the rest as it
/// was.
pub(crate) fn rewrite(html: &str, mut change: impl FnMut(&Tag) -> Option<String>) -> String {
    walk(html, |tag, _| change(tag).map(|tag| (tag, None)), |_| ())
}

/// [`rewrite`], with what a raw-text element (`<style>`) holds handed to `change` beside its
/// start tag: the answer is the tag as it is written, and the element's text when that changes
/// too.
pub(crate) fn rewrite_texts(
    html: &str,
    change: impl FnMut(&Tag, Option<&str>) -> Option<(String, Option<String>)>,
) -> String {
    walk(html, change, |_| ())
}

/// [`rewrite`], telling `read` how many bytes each look for a tag went through.
fn walk(
    html: &str,
    mut change: impl FnMut(&Tag, Option<&str>) -> Option<(String, Option<String>)>,
    mut read: impl FnMut(usize),
) -> String {
    let mut out = String::with_capacity(html.len());
    let mut kept = 0;
    let mut at = 0;
    while let Some(found) = html.get(at..).and_then(|rest| rest.find('<')) {
        let open = at + found;
        let Some(rest) = html.get(open..) else {
            break;
        };
        if let Some(comment) = rest.strip_prefix("<!--") {
            at = comment
                .find("-->")
                .map_or(html.len(), |end| open + 4 + end + 3);
            continue;
        }
        let (tag, length) = match start_tag(rest) {
            Opened::Tag(tag, length) => (tag, length),
            Opened::NoTag => {
                at = open + 1;
                continue;
            }
            // A tag the text ends inside is dropped by a parser with all it holds: there is no
            // tag after it, and looking for one at each `<` it holds would read the rest again
            // every time.
            Opened::Unended => {
                read(rest.len());
                break;
            }
        };
        read(length);
        at = open + length;
        let end = RAW
            .contains(&tag.name.as_str())
            .then(|| closing_of(html, at, &tag.name));
        // `at` and `end` are both tag boundaries
        let text = end.and_then(|end| html.get(at..end));
        if let Some((written, rewritten)) = change(&tag, text) {
            out.push_str(html.get(kept..open).unwrap_or_default()); // both ends are boundaries
            out.push_str(&written);
            kept = at;
            if let (Some(rewritten), Some(end)) = (rewritten, end) {
                out.push_str(&rewritten);
                kept = end;
            }
        }
        if let Some(end) = end {
            at = end;
        }
    }
    out.push_str(html.get(kept..).unwrap_or_default()); // `kept` is a tag's end
    out
}

/// Every start tag of `html`, told to `see`.
pub(crate) fn each(html: &str, mut see: impl FnMut(&Tag)) {
    rewrite(html, |tag| {
        see(tag);
        None
    });
}

/// Where `</name` next starts at or after `from`, or the end of `html`.
fn closing_of(html: &str, from: usize, name: &str) -> usize {
    let bytes = html.as_bytes();
    let closing = format!("</{name}");
    (from..bytes.len())
        .find(|at| {
            bytes
                .get(*at..*at + closing.len())
                .is_some_and(|here| here.eq_ignore_ascii_case(closing.as_bytes()))
        })
        .unwrap_or(bytes.len()) // never closed: the rest is its text
}

/// What a `<` opens.
enum Opened {
    /// A start tag, and its length.
    Tag(Tag, usize),
    /// No start tag.
    NoTag,
    /// A start tag the text ends before the end of.
    Unended,
}

/// What `text` opens with.
fn start_tag(text: &str) -> Opened {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'<') || !bytes.get(1).is_some_and(u8::is_ascii_alphabetic) {
        return Opened::NoTag;
    }
    match to_its_end(text) {
        Some((tag, length)) => Opened::Tag(tag, length),
        None => Opened::Unended,
    }
}

/// The start tag that begins `text`, and its length; `None` when the text ends first.
fn to_its_end(text: &str) -> Option<(Tag, usize)> {
    let bytes = text.as_bytes();
    let space = |byte: u8| byte.is_ascii_whitespace();
    let skip = |mut at: usize, past: &dyn Fn(u8) -> bool| {
        while bytes.get(at).is_some_and(|byte| past(*byte)) {
            at += 1;
        }
        at
    };
    let mut at = skip(1, &|byte| !space(byte) && byte != b'/' && byte != b'>');
    let mut tag = Tag::new(&text.get(1..at)?.to_ascii_lowercase());
    loop {
        at = skip(at, &space);
        match bytes.get(at)? {
            b'>' => return Some((tag, at + 1)),
            b'/' => {
                tag.closed = bytes.get(at + 1) == Some(&b'>');
                at += 1;
                continue;
            }
            _ => {}
        }
        let start = at;
        // The first byte is the name's whatever it is, `=` included, as the HTML tokenizer has it.
        at = skip(at + 1, &|byte| {
            !space(byte) && !matches!(byte, b'/' | b'>' | b'=')
        });
        let name = text.get(start..at)?.to_ascii_lowercase();
        at = skip(at, &space);
        if bytes.get(at) != Some(&b'=') {
            tag.attrs.push((name, None));
            continue;
        }
        at = skip(at + 1, &space);
        let value = match bytes.get(at)? {
            quote @ (b'"' | b'\'') => {
                let from = at + 1;
                let end = skip(from, &|byte| byte != *quote);
                bytes.get(end)?;
                at = end + 1;
                text.get(from..end)?
            }
            _ => {
                let from = at;
                at = skip(at, &|byte| !space(byte) && byte != b'>');
                text.get(from..at)?
            }
        };
        tag.attrs.push((name, Some(value.to_owned())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tags that never close, by the thousand, are read through once, not once from each `<`.
    #[test]
    fn a_tag_that_never_closes_is_read_once() {
        for piece in ["<a ", "<a x=\"", "<a x='<b "] {
            let html = piece.repeat(100_000);
            let mut read = 0;
            let same = walk(&html, |_, _| None, |bytes| read += bytes);
            assert_eq!(same, html);
            assert!(read <= html.len(), "{piece:?}: {read} of {}", html.len());
        }
    }

    #[test]
    fn only_the_tags_answered_for_are_written_again() {
        let html = "<!-- <a href=x> --><style>a[title=\"<a>\"]{}</style>\
                    <P><A  HREF='#a>b' download>x < y</a></P>";
        let mut seen = Vec::new();
        let same = rewrite(html, |tag| {
            seen.push(tag.name().to_owned());
            None
        });
        assert_eq!(same, html);
        assert_eq!(seen, ["style", "p", "a"]);
        let changed = rewrite(html, |tag| {
            (tag.name() == "a").then(|| {
                assert_eq!(tag.attr("href"), Some("#a>b"));
                let mut tag = tag.clone();
                tag.set("href", "#c");
                tag.written()
            })
        });
        assert!(
            changed.ends_with("<P><a href=\"#c\" download>x < y</a></P>"),
            "{changed}"
        );
    }
}
