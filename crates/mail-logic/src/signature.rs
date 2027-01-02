//! A signature in a document: where it is, which one it is, and the one edit that puts another
//! in its place.
//!
//! The editor has no container to keep a signature in. What it has is the `-- ` separator, an
//! object ([`Object::Signature`]), with the signature's paragraphs after it, as RFC 3676 lays a
//! text part out. So the signature is read from the last separator to what ends it: the quoted
//! original, a quoted passage, the forwarded block, or the end. When its first nodes say what one
//! of the identity's signatures says, it is that one and only those nodes are it, so words typed
//! under a signature survive its being changed.
//!
//! A signature's pictures are held in its HTML as `data:` URLs. In a document each is named by
//! its `cid:` ([`ContentId::of_signature_picture`]), and the draft carries the bytes.

use std::ops::Range;

use crate::reader::{SanitizePolicy, draft_blocks, sanitize};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mail_domain::mime::{INLINE_BUDGET, ParsedPart};
use mail_domain::{ContentId, Draft, Inline, Signature, SignatureId, SignatureUse};

use crate::editor::{
    Doc, Node, Object, Op, ParaKind, ends_signature, nodes_from_blocks, nodes_from_plain, runs_text,
};

/// Where a reply's signature goes when it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Placement {
    /// Under the quoted original, at the very end, as Apple Mail places it unless asked.
    #[default]
    BelowQuote,
    /// Under what was written and above the quoted original.
    AboveQuote,
}

/// Which default a draft starts with: a reply's or a forward's, or a new message's.
pub fn purpose_of(draft: &Draft) -> SignatureUse {
    if draft.in_reply_to.is_some() || draft.forward_of.is_some() {
        SignatureUse::Replies
    } else {
        SignatureUse::NewMail
    }
}

/// A picture a signature holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub cid: ContentId,
    /// One of the media types a body shows (`mail_domain::embeddable`).
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

impl Picture {
    /// The picture that `bytes` of the media type `mime` are.
    pub fn new(mime: &'static str, bytes: Vec<u8>) -> Self {
        Picture {
            cid: ContentId::of_signature_picture(&bytes),
            mime,
            bytes,
        }
    }

    /// What it is called as a part of a message.
    pub fn name(&self) -> String {
        let kind = self.mime.rsplit('/').next().unwrap_or(self.mime); // `rsplit` always yields one
        format!("signature.{kind}")
    }

    /// It as a part to draw.
    pub fn part(&self) -> ParsedPart {
        ParsedPart {
            name: self.name(),
            mime: mail_domain::media_type::parse(self.mime),
            bytes: self.bytes.clone(),
            inline: Inline::Embedded {
                cid: self.cid.clone(),
            },
            remote: None,
        }
    }
}

/// The pictures `signature` holds, each once.
pub fn pictures_of(signature: &Signature) -> Vec<Picture> {
    signature
        .html
        .as_deref()
        .map_or_else(Vec::new, |html| referred(html).1)
}

/// Whether `pictures` are more than a message's body may carry, measured as a reopened draft
/// spends them: as base64.
pub fn over_budget(pictures: &[Picture]) -> bool {
    let shown: usize = pictures
        .iter()
        .map(|picture| picture.bytes.len().div_ceil(3) * 4)
        .sum();
    shown > INLINE_BUDGET
}

/// Written HTML with each picture it names by `cid:` held in it, as a signature keeps it.
pub fn holding(html: &str, pictures: &[Picture]) -> String {
    pictures.iter().fold(html.to_owned(), |html, picture| {
        html.replace(
            &format!("src=\"cid:{}\"", picture.cid),
            &format!(
                "src=\"data:{};base64,{}\"",
                picture.mime,
                STANDARD.encode(&picture.bytes)
            ),
        )
    })
}

/// A signature's HTML with each picture it holds named by its `cid:`, and those pictures, each
/// once. A `data:` URL that is no picture a body shows stays as it is, for the sanitizer.
fn referred(html: &str) -> (String, Vec<Picture>) {
    const OPEN: &str = "src=\"data:";
    let mut out = String::with_capacity(html.len());
    let mut pictures: Vec<Picture> = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find(OPEN) {
        let url = &rest[at + OPEN.len()..];
        let Some(end) = url.find('"') else {
            break;
        };
        let read = url[..end].split_once(";base64,").and_then(|(mime, data)| {
            let mime = mail_domain::embeddable(&mail_domain::media_type::parse(mime))?;
            // What does not decode is no picture, and stays for the sanitizer.
            Some(Picture::new(mime, STANDARD.decode(data).ok()?))
        });
        match read {
            Some(picture) => {
                out.push_str(&rest[..at]);
                out.push_str(&format!("src=\"cid:{}\"", picture.cid));
                if pictures.iter().all(|had| had.cid != picture.cid) {
                    pictures.push(picture);
                }
            }
            None => out.push_str(&rest[..at + OPEN.len() + end + 1]),
        }
        rest = &url[end + 1..];
    }
    out.push_str(rest);
    (out, pictures)
}

/// The editor's nodes for `signature`: its HTML when it was written in the composer, read the
/// way a draft's is, else its text. A picture in it is named by its `cid:`.
pub fn nodes_of(signature: &Signature) -> Vec<Node> {
    let nodes = match &signature.html {
        // HTML too large or too deep to sanitize is no nodes, and the signature's text is read
        // below as it is for a signature written without HTML.
        Some(html) => {
            let (html, pictures) = referred(html);
            let parts: Vec<ParsedPart> = pictures.iter().map(Picture::part).collect();
            match sanitize(&html, SanitizePolicy::CURRENT) {
                Ok(safe) => trimmed(nodes_from_blocks(&draft_blocks(&safe, &parts))),
                Err(_) => Vec::new(),
            }
        }
        None => Vec::new(),
    };
    if nodes.iter().any(|node| !blank(node)) {
        return nodes;
    }
    nodes_from_plain(signature.text.trim_matches(['\r', '\n']))
}

/// `nodes` without the empty lines before and after what they say.
fn trimmed(mut nodes: Vec<Node>) -> Vec<Node> {
    while nodes.last().is_some_and(blank) {
        nodes.pop();
    }
    let lead = nodes.iter().take_while(|node| blank(node)).count();
    nodes.split_off(lead)
}

/// The signature pictures `nodes` show.
fn shown(nodes: &[Node]) -> Vec<ContentId> {
    nodes
        .iter()
        .filter_map(|node| match node {
            Node::Object(Object::Image { src, .. }) => {
                src.cid().filter(ContentId::is_signature_picture)
            }
            Node::Object(_) | Node::Para { .. } => None,
        })
        .collect()
}

/// `nodes` as plain text: a line a paragraph, a list item with its marker, an object by what it
/// stands for. What a signature written in the composer keeps as its text.
pub fn plain_of(nodes: &[Node]) -> String {
    let lines: Vec<String> = nodes
        .iter()
        .filter_map(|node| match node {
            Node::Para { kind, runs, .. } => {
                let text = runs_text(runs);
                Some(match kind {
                    ParaKind::Bullet => format!("- {text}"),
                    ParaKind::Todo(_) => format!("[ ] {text}"),
                    _ => text,
                })
            }
            Node::Object(Object::Divider) => Some("----".to_owned()),
            Node::Object(Object::Image { alt, .. }) if !alt.is_empty() => Some(alt.clone()),
            Node::Object(_) => None,
        })
        .collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

/// Where the signature is in `doc`: from its separator to what ends it.
pub fn region(doc: &Doc) -> Option<Range<usize>> {
    let start = doc
        .nodes
        .iter()
        .rposition(|node| matches!(node, Node::Object(Object::Signature)))?;
    let end = doc.nodes[start + 1..]
        .iter()
        .position(ends_signature)
        .map_or(doc.nodes.len(), |at| start + 1 + at);
    Some(start..end)
}

/// Which of `known` the signature in `doc` is, the longest that fits, and the nodes that
/// are it: the separator and the fewest nodes after it that say what the signature says and
/// show its pictures, or show none of them, as plain text does. `None` when there is no signature, or it has been changed from every one
/// of them.
pub fn recognise(doc: &Doc, known: &[Signature]) -> Option<(SignatureId, Range<usize>)> {
    let found = region(doc)?;
    let after = found.start + 1;
    known
        .iter()
        .filter(|signature| !signature.is_blank())
        .filter_map(|signature| {
            let wanted = words(&signature.text);
            let pictures = shown(&nodes_of(signature));
            (after..=found.end)
                .find(|&end| words(&plain_of(&doc.nodes[after..end])) == wanted)
                .and_then(|end| {
                    with_pictures(&doc.nodes[..found.end], after, end, &pictures, &wanted)
                })
                .map(|end| (signature.id, found.start..end))
        })
        // One signature may be another's first line.
        .max_by_key(|(_, at)| at.end)
}

/// Where the signature that starts at `after` and says its words by `end` ends once the
/// `pictures` under those words are its too. `None` when only some of them are there. A document
/// with none of them, a plain one, has the signature by its words, if it has any.
fn with_pictures(
    nodes: &[Node],
    after: usize,
    end: usize,
    pictures: &[ContentId],
    words: &str,
) -> Option<usize> {
    let mut last = end;
    for (index, node) in nodes.iter().enumerate().skip(end) {
        if shown(std::slice::from_ref(node))
            .iter()
            .any(|cid| pictures.contains(cid))
        {
            last = index + 1;
        } else if !blank(node) {
            break;
        }
    }
    let held = shown(&nodes[after..last]);
    if held.is_empty() && !words.is_empty() {
        return Some(end);
    }
    pictures
        .iter()
        .all(|cid| held.contains(cid))
        .then_some(last)
}

/// The edit that makes `doc`'s signature `next`, or takes it off with `None`, and the node the
/// signature then starts at. `None` when there is nothing to do.
///
/// The signature there is replaced: only its own nodes when it is one of `known`, else all of it
/// but the words typed on after one of them, which stay below on a line of their own.
/// With none, `next` goes under the quoted original, or above it for [`Placement::AboveQuote`],
/// and at the end of a message that quotes nothing.
pub fn swap(
    doc: &Doc,
    known: &[Signature],
    next: Option<&Signature>,
    placement: Placement,
) -> Option<(Op, usize)> {
    let put: Vec<Node> = match next.filter(|signature| !signature.is_blank()) {
        Some(signature) => std::iter::once(Node::Object(Object::Signature))
            .chain(nodes_of(signature))
            .collect(),
        None => Vec::new(),
    };
    let at = recognise(doc, known)
        .map(|(_, at)| at)
        .or_else(|| region(doc))
        .or_else(|| {
            let index = match placement {
                Placement::AboveQuote => doc.nodes.iter().position(ends_signature),
                Placement::BelowQuote => None,
            }
            .unwrap_or_else(|| after_last_words(doc));
            (!put.is_empty()).then_some(index..index)
        })?;
    let mut nodes = put;
    if doc.nodes[at.clone()] == nodes[..] {
        return None;
    }
    if let Some(typed) = typed_on(doc, &at, known) {
        nodes.extend(nodes_from_plain(&typed));
    }
    // A document ends in a paragraph and is never empty: a line to type on after an object.
    let before_ok = at.start > 0 && matches!(doc.nodes[at.start - 1], Node::Para { .. });
    let ends = at.end == doc.nodes.len();
    let last_is_para = match nodes.last() {
        Some(node) => matches!(node, Node::Para { .. }),
        None => before_ok,
    };
    if ends && !last_is_para {
        nodes.push(Node::plain(ParaKind::Paragraph, ""));
    }
    Some((
        Op::Replace {
            index: at.start,
            take: at.len(),
            nodes,
        },
        at.start,
    ))
}

/// The words in `at` after those of the one of `known` it begins with, when it is that signature
/// with more typed on.
fn typed_on(doc: &Doc, at: &Range<usize>, known: &[Signature]) -> Option<String> {
    let text = plain_of(doc.nodes.get(at.start + 1..at.end)?);
    known
        .iter()
        // Every text begins with none.
        .filter(|signature| !signature.text.trim().is_empty())
        .filter_map(|signature| text.strip_prefix(signature.text.trim()))
        // "Ada" is not what "Adam" begins with.
        .filter(|more| !more.starts_with(char::is_alphanumeric))
        // The longest signature it begins with is the one it was, with nothing typed on too.
        .min_by_key(|more| more.len())
        .map(|more| more.trim().to_owned())
        .filter(|more| !more.is_empty())
}

/// Whether `doc` says nothing outside its signature but unformatted paragraphs: a draft nobody has
/// written richly.
pub fn unformatted(doc: &Doc) -> bool {
    let signature = region(doc).unwrap_or(0..0);
    doc.nodes
        .iter()
        .enumerate()
        .filter(|(index, _)| !signature.contains(index))
        .all(|(_, node)| match node {
            Node::Para {
                kind: ParaKind::Paragraph,
                runs,
                ..
            } => *node == Node::plain(ParaKind::Paragraph, runs_text(runs)),
            _ => false,
        })
}

/// Where a signature goes at the end of `doc`: after the last node with something in it, so the
/// empty line a new message opens on stays above it, to type on.
fn after_last_words(doc: &Doc) -> usize {
    doc.nodes
        .iter()
        .rposition(|node| !blank(node))
        .map_or(doc.nodes.len().min(1), |at| at + 1)
}

/// Whether a node says nothing: an empty paragraph.
fn blank(node: &Node) -> bool {
    matches!(node, Node::Para { runs, .. } if runs_text(runs).trim().is_empty())
}

/// `text`'s words, each run of white space one space: what two signatures are compared by, since
/// a paragraph break and a line break are the same in a signature.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod picture_tests {
    use super::*;
    use mail_domain::IsDefault;

    /// A signature of `words` with one picture under them.
    fn pictured(words: &str) -> (Signature, Picture) {
        let picture = Picture::new("image/png", b"not really a png".to_vec());
        let html = format!("<p>{words}</p><img alt=\"\" src=\"cid:{}\">", picture.cid);
        let signature = Signature {
            id: SignatureId::generate(),
            identity: mail_domain::IdentityId::generate(),
            name: "Logo".to_owned(),
            html: Some(holding(&html, std::slice::from_ref(&picture))),
            text: words.to_owned(),
            new_mail: IsDefault::Default,
            replies: IsDefault::Default,
        };
        (signature, picture)
    }

    #[test]
    fn a_picture_is_held_as_data_and_named_by_its_cid_in_a_document() {
        let (signature, picture) = pictured("Ada");
        let html = signature.html.as_deref().unwrap_or_default(); // set just above
        assert!(html.contains("src=\"data:image/png;base64,"), "{html}");
        assert_eq!(pictures_of(&signature), std::slice::from_ref(&picture));
        assert_eq!(shown(&nodes_of(&signature)), [picture.cid]);
    }

    /// A signature is recognised with its picture as part of it, so it is swapped whole.
    #[test]
    fn a_signature_is_recognised_with_its_picture() {
        for words in ["Ada", ""] {
            let (signature, _) = pictured(words);
            let mut nodes = vec![
                Node::plain(ParaKind::Paragraph, "Hi"),
                Node::Object(Object::Signature),
            ];
            nodes.extend(nodes_of(&signature));
            let whole = nodes.len();
            nodes.push(Node::plain(ParaKind::Paragraph, ""));
            let found = recognise(&Doc { nodes }, std::slice::from_ref(&signature));
            assert_eq!(found, Some((signature.id, 1..whole)), "{words:?}");
        }
    }

    /// A plain message has the words and no picture; one of pictures alone has nothing to go by.
    #[test]
    fn a_plain_message_has_a_pictured_signature_by_its_words() {
        for (words, found) in [("Ada", Some(1..3)), ("", None)] {
            let (signature, _) = pictured(words);
            let doc = Doc {
                nodes: vec![
                    Node::plain(ParaKind::Paragraph, "Hi"),
                    Node::Object(Object::Signature),
                    Node::plain(ParaKind::Paragraph, words),
                ],
            };
            let got = recognise(&doc, std::slice::from_ref(&signature));
            assert_eq!(got.map(|(_, at)| at), found, "{words:?}");
        }
    }
}
