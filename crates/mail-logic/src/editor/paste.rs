//! A paste: clipboard HTML or plain text, turned into edits at the selection.

use crate::reader::{SanitizePolicy, from_html, sanitize};
use email_sanitize::{Css, RemoteImages};

use crate::editor::convert::{nodes_from_blocks, nodes_from_plain};
use crate::editor::doc::{Doc, Marks, Node, ParaKind, Pos, Range};
use crate::editor::error::OpError;
use crate::editor::input::{Edit, InputEvent, Record, at, without_selection};
use crate::editor::keys::Caret;
use crate::editor::op::Op;
use crate::editor::text::{grapheme_len, node_len, runs_text};

/// Clipboard HTML goes through `sanitize`, then `from_html`, then nodes. Plain text is
/// paragraphs. One plain paragraph is typed into the line; anything more is inserted as nodes.
/// Into a code block it all goes as the plain text it is, whatever else the clipboard holds.
///
/// The sanitizer keeps the clipboard's inline styles, since a word processor writes bold and
/// italic as a span's `font-weight` and `font-style`; `from_html` reads those two, and the size,
/// colour and font only in the form mailo writes them (`crate::reader`'s block styles), and no more.
pub(crate) fn paste(doc: &Doc, selection: Range, event: &InputEvent) -> Result<Edit, OpError> {
    let plain = || nodes_from_plain(event.data.as_deref().unwrap_or(""));
    let nodes = match &event.html {
        Some(html) => {
            let policy = SanitizePolicy {
                css: Css::Scrubbed,
                ..SanitizePolicy::CURRENT
            };
            // HTML too large or too deep to sanitize is pasted as the clipboard's plain text, as
            // a clipboard with no HTML is.
            match sanitize(html, policy) {
                Ok(safe) => nodes_from_blocks(&from_html(&safe, &[], RemoteImages::Blocked).blocks),
                Err(_) => plain(),
            }
        }
        None => plain(),
    };
    let (mut ops, after) = without_selection(doc, selection)?;
    let start = selection.start;
    if matches!(
        after.nodes.get(start.node),
        Some(Node::Para {
            kind: ParaKind::Code,
            ..
        })
    ) {
        let text = plain_of(event, &nodes);
        if text.is_empty() {
            return Ok(Edit {
                ops: Vec::new(),
                caret: at(selection.end),
                record: Record::Skip,
            });
        }
        let caret = Caret::at(start.node, start.offset + grapheme_len(&text));
        ops.push(Op::Insert {
            at: start,
            text,
            marks: Marks::new(),
        });
        return Ok(Edit {
            record: Record::Structural,
            ops,
            caret,
        });
    }
    let (put, caret) = put_at(&after, start, nodes);
    ops.extend(put);
    Ok(Edit {
        record: if ops.is_empty() {
            Record::Skip
        } else {
            Record::Structural
        },
        ops,
        caret,
    })
}

/// The ops that put `nodes` into `doc` at `start`, and the caret after them. One plain paragraph
/// is typed into the line; anything more is inserted as nodes.
pub(super) fn put_at(doc: &Doc, start: Pos, nodes: Vec<Node>) -> (Vec<Op>, Caret) {
    let mut ops = Vec::new();
    let caret = match nodes.as_slice() {
        [] => at(start),
        [
            Node::Para {
                kind: ParaKind::Paragraph,
                runs,
                ..
            },
        ] if matches!(doc.nodes.get(start.node), Some(Node::Para { .. })) => {
            let mut offset = start.offset;
            for run in runs {
                ops.push(Op::Insert {
                    at: Pos::new(start.node, offset),
                    text: run.text.clone(),
                    marks: run.marks.clone(),
                });
                offset += grapheme_len(&run.text);
            }
            Caret::at(start.node, offset)
        }
        _ => {
            let last = nodes.len() - 1;
            let last_len = node_len(&nodes[last]);
            let first = first_inserted(doc, start);
            ops.push(Op::InsertNodes { at: start, nodes });
            Caret::at(first + last, last_len)
        }
    };
    (ops, caret)
}

/// The clipboard as plain text: its own, or, when it held only HTML, the words of `nodes`.
fn plain_of(event: &InputEvent, nodes: &[Node]) -> String {
    match event.data.as_deref() {
        Some(text) if !text.is_empty() => text.replace("\r\n", "\n"),
        _ => nodes
            .iter()
            .filter_map(|node| match node {
                Node::Para { runs, .. } => Some(runs_text(runs)),
                Node::Object(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// Where the first of the nodes [`Op::InsertNodes`] puts at `start` lands.
fn first_inserted(doc: &Doc, start: Pos) -> usize {
    match doc.nodes.get(start.node) {
        None => start.node,
        Some(node @ Node::Para { .. }) if node_len(node) == 0 => start.node,
        Some(_) if start.offset == 0 => start.node,
        Some(_) => start.node + 1,
    }
}
