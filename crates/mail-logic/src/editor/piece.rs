//! Words put into a message that is being written, a template's: at the caret, above the
//! signature and the quoted original, replacing nothing.

use crate::editor::doc::{Doc, Node, Object, ParaKind, Pos};
use crate::editor::keys::Caret;
use crate::editor::mention::ends_signature;
use crate::editor::op::Op;
use crate::editor::paste::put_at;
use crate::editor::text::{node_len, runs_text};

/// The ops that put `piece` into `doc` at `caret`, and the caret after them: one undo step when
/// applied together. A caret under the signature or the quoted original is taken to the end of
/// what is above them. A message with a signature keeps its own, and `piece`'s is left out.
pub fn insertion(doc: &Doc, caret: Pos, piece: &[Node]) -> (Vec<Op>, Caret) {
    let signed = doc.nodes.iter().any(separator);
    let end = match piece.iter().position(separator) {
        Some(at) if signed => at,
        _ => piece.len(),
    };
    let mut nodes = piece[..end].to_vec();
    while nodes.last().is_some_and(empty) {
        nodes.pop();
    }
    let lead = nodes.iter().take_while(|node| empty(node)).count();
    let mut nodes = nodes.split_off(lead);
    let stays = Caret::at(caret.node, caret.offset);
    if nodes.is_empty() {
        return (Vec::new(), stays);
    }
    let limit = below(doc);
    // A document ends in a paragraph: a line to type on after an object put at its end.
    let line = |nodes: &mut Vec<Node>, at: usize| {
        if at + 1 >= doc.nodes.len() && matches!(nodes.last(), Some(Node::Object(_))) {
            nodes.push(Node::plain(ParaKind::Paragraph, ""));
        }
    };
    if caret.node < limit {
        line(&mut nodes, caret.node);
        return put_at(doc, caret, nodes);
    }
    // Put on lines of their own, never run on from the words above.
    let at = match limit.checked_sub(1) {
        Some(above) => Pos::new(above, doc.nodes.get(above).map_or(0, node_len)),
        None => Pos::new(0, 0),
    };
    line(&mut nodes, at.node);
    let last = nodes.len() - 1;
    let last_len = node_len(&nodes[last]);
    let replaces = doc.nodes.get(at.node).is_some_and(empty);
    let first = if replaces || at.offset == 0 {
        at.node
    } else {
        at.node + 1
    };
    (
        vec![Op::InsertNodes { at, nodes }],
        Caret::at(first + last, last_len),
    )
}

/// Where what is under the person's words starts: the signature, or the quoted original with the
/// line that says whose it is; the end of `doc` when it has neither.
fn below(doc: &Doc) -> usize {
    let quoted = |node: &Node| {
        matches!(
            node,
            Node::Para {
                kind: ParaKind::Quote,
                ..
            }
        )
    };
    let original = doc.nodes.iter().enumerate().position(|(index, node)| {
        if separator(node) {
            return true;
        }
        if !quoted(node) {
            return ends_signature(node);
        }
        // A quotation the person wrote has their words after it; the original's does not.
        doc.nodes[index..]
            .iter()
            .take_while(|node| !separator(node))
            .all(|node| quoted(node) || empty(node))
    });
    let Some(at) = original else {
        return doc.nodes.len();
    };
    let attributed = at > 0
        && quoted(&doc.nodes[at])
        && matches!(&doc.nodes[at - 1], Node::Para { runs, .. }
            if runs_text(runs).trim_end().ends_with("wrote:"));
    if attributed { at - 1 } else { at }
}

fn separator(node: &Node) -> bool {
    matches!(node, Node::Object(Object::Signature))
}

/// Whether a node is an empty paragraph.
fn empty(node: &Node) -> bool {
    matches!(node, Node::Para { runs, .. } if runs_text(runs).is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::op::apply_all;
    use crate::editor::text::runs_text;

    fn para(text: &str) -> Node {
        Node::plain(ParaKind::Paragraph, text)
    }

    fn signature() -> Node {
        Node::Object(Object::Signature)
    }

    fn quoted() -> Node {
        Node::Object(Object::QuotedMessage {
            who: "Ada".to_owned(),
            when: "Monday".to_owned(),
            body: Vec::new(),
        })
    }

    /// `doc` once `piece` is put at `caret`, a paragraph by its text and an object by a word.
    fn put(doc: &[Node], caret: (usize, usize), piece: &[Node]) -> Vec<String> {
        let mut doc = Doc {
            nodes: doc.to_vec(),
        };
        let (ops, _) = insertion(&doc, Pos::new(caret.0, caret.1), piece);
        apply_all(&mut doc, ops).expect("the edits apply");
        doc.nodes
            .iter()
            .map(|node| match node {
                Node::Para { runs, .. } => runs_text(runs),
                Node::Object(Object::Signature) => "--".to_owned(),
                Node::Object(_) => "[quote]".to_owned(),
            })
            .collect()
    }

    #[test]
    fn one_line_is_typed_in_at_the_caret_and_replaces_nothing() {
        let doc = [para("Dear Ada, "), signature(), para("Me")];
        assert_eq!(
            put(&doc, (0, 10), &[para("thank you.")]),
            ["Dear Ada, thank you.", "--", "Me"]
        );
    }

    #[test]
    fn a_caret_under_the_signature_or_the_quote_puts_it_above_them_without_its_signature() {
        let piece = [para("One"), para("Two"), signature(), para("Theirs")];
        let signed = [para("Hi"), signature(), para("Me")];
        assert_eq!(
            put(&signed, (2, 2), &piece),
            ["Hi", "One", "Two", "--", "Me"]
        );
        let reply = [para("Hi"), quoted(), signature(), para("Me")];
        assert_eq!(
            put(&reply, (3, 0), &piece),
            ["Hi", "One", "Two", "[quote]", "--", "Me"]
        );
    }

    #[test]
    fn a_message_with_no_signature_takes_the_templates() {
        let piece = [para("Words"), signature(), para("Theirs")];
        assert_eq!(put(&[para("")], (0, 0), &piece), ["Words", "--", "Theirs"]);
    }
}
