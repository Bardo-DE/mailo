//! A signature in a document: where it is, which one it is, and the one edit that puts another
//! in its place.
//!
//! The editor has no container to keep a signature in. What it has is the `-- ` separator, an
//! object ([`Object::Signature`]), with the signature's paragraphs after it, as RFC 3676 lays a
//! text part out. So the signature is read from the last separator to what ends it: the quoted
//! original, a quoted passage, the forwarded block, or the end. When its first nodes say what one
//! of the identity's signatures says, it is that one and only those nodes are it, so words typed
//! under a signature survive its being changed.

use std::ops::Range;

use crate::reader::{SanitizePolicy, from_html, sanitize};
use email_sanitize::RemoteImages;
use mail_domain::{Draft, Signature, SignatureId, SignatureUse};

use crate::editor::{
    Doc, FORWARDED, Node, Object, Op, ParaKind, nodes_from_blocks, nodes_from_plain, runs_text,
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

/// The editor's nodes for `signature`: its HTML when it was written in the composer, read the
/// way a draft's is, else its text.
pub fn nodes_of(signature: &Signature) -> Vec<Node> {
    let nodes = match &signature.html {
        // HTML too large or too deep to sanitize is no nodes, and the signature's text is read
        // below as it is for a signature written without HTML.
        Some(html) => match sanitize(html, SanitizePolicy::CURRENT) {
            Ok(safe) => nodes_from_blocks(&from_html(&safe, &[], RemoteImages::Blocked).blocks),
            Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    if nodes.iter().any(|node| !blank(node)) {
        return nodes;
    }
    nodes_from_plain(signature.text.trim_matches(['\r', '\n']))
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
/// are it: the separator and the fewest nodes after it that say what the signature says. `None` when there is no signature, or
/// it has been changed from every one of them.
pub fn recognise(doc: &Doc, known: &[Signature]) -> Option<(SignatureId, Range<usize>)> {
    let found = region(doc)?;
    let after = found.start + 1;
    known
        .iter()
        .filter(|signature| !signature.is_blank())
        .filter_map(|signature| {
            let wanted = words(&signature.text);
            (after..=found.end)
                .find(|&end| words(&plain_of(&doc.nodes[after..end])) == wanted)
                .map(|end| (signature.id, found.start..end))
        })
        // One signature may be another's first line.
        .max_by_key(|(_, at)| at.end)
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
        .filter(|signature| !signature.is_blank())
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

/// What ends a signature read down from its separator: the quoted original, a quoted passage, or
/// the forwarded block's first line.
fn ends_signature(node: &Node) -> bool {
    match node {
        Node::Object(Object::QuotedMessage { .. }) => true,
        Node::Para {
            kind: ParaKind::Quote,
            ..
        } => true,
        Node::Para { runs, .. } => runs_text(runs).trim() == FORWARDED,
        Node::Object(_) => false,
    }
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
