//! The document a stored draft opens as: the composer's HTML when it wrote one, else the text,
//! with its `-- ` signature and a quoted original folded into one object.
//!
//! Here rather than in the window because a draft is opened as a document on both sides of it:
//! the composer edits one, and [`crate::signature`] puts a signature into one when From changes,
//! whether or not a composer is open on the draft.

use crate::reader::{Block, Dir, ParaStyle, SanitizePolicy, Span, draft_blocks, sanitize};
use mail_domain::Draft;
use mail_domain::mime::{Delsp, ParsedPart, unflow};

use crate::editor::{Doc, Node, Object, ParaKind, nodes_from_blocks, nodes_from_plain, runs_text};

/// The document a stored draft holds: its HTML when the composer wrote one, else its text. Its
/// images are found among `inline`, the draft's own pictures; one not there is dropped.
pub fn doc_of(draft: &Draft, inline: &[ParsedPart]) -> Doc {
    // `Draft.text` is `format=flowed`: its soft breaks are not the author's.
    let from_text = || doc_from_text(&unflow(&draft.text, Delsp::No));
    let nodes = match &draft.html {
        // HTML too large or too deep to sanitize opens as the draft's text, as a draft with no
        // HTML does.
        Some(html) => match sanitize(html, SanitizePolicy::CURRENT) {
            Ok(safe) => separated(nodes_from_blocks(&draft_blocks(&safe, inline))),
            Err(_) => from_text(),
        },
        None => from_text(),
    };
    finish(nodes)
}

/// `nodes` with the signature separator the composer wrote as `<p>-- </p>` an object again: the
/// last paragraph that says only `--`, as RFC 3676 reads the last `-- ` line of a text part.
/// Read back as a paragraph it would be words the person could type over, and a signature no
/// picker could find.
fn separated(mut nodes: Vec<Node>) -> Vec<Node> {
    let separator = nodes.iter().rposition(|node| {
        matches!(node, Node::Para { kind: ParaKind::Paragraph, runs, .. }
            if runs_text(runs).trim() == "--")
    });
    if let Some(at) = separator {
        nodes[at] = Node::Object(Object::Signature);
    }
    nodes
}

/// A document ends in a paragraph, so there is always a line to type on after an object.
fn finish(mut nodes: Vec<Node>) -> Doc {
    if !matches!(nodes.last(), Some(Node::Para { .. })) {
        nodes.push(Node::plain(ParaKind::Paragraph, ""));
    }
    Doc { nodes }
}

/// Plain draft text as nodes: paragraphs, the `-- ` signature, and a quoted original folded
/// into one object.
pub fn doc_from_text(text: &str) -> Vec<Node> {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut nodes = Vec::new();
    let mut body = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if line == "-- " {
            push_body(&mut nodes, &mut body);
            nodes.push(Node::Object(Object::Signature));
            index += 1;
            continue;
        }
        if let Some((who, when)) = attribution(line) {
            let quoted: Vec<&str> = lines[index + 1..]
                .iter()
                .take_while(|line| line.starts_with('>'))
                .copied()
                .collect();
            push_body(&mut nodes, &mut body);
            index += 1 + quoted.len();
            nodes.push(Node::Object(Object::QuotedMessage {
                who,
                when,
                body: quoted_blocks(&quoted),
            }));
            continue;
        }
        body.push(line);
        index += 1;
    }
    push_body(&mut nodes, &mut body);
    if !matches!(nodes.first(), Some(Node::Para { .. })) {
        nodes.insert(0, Node::plain(ParaKind::Paragraph, ""));
    }
    nodes
}

fn push_body(nodes: &mut Vec<Node>, body: &mut Vec<&str>) {
    let text = body.join("\n");
    body.clear();
    if text.trim().is_empty() {
        return;
    }
    nodes.extend(nodes_from_plain(text.trim_matches('\n')));
}

/// `On {when}, {who} wrote:` as `(who, when)`.
fn attribution(line: &str) -> Option<(String, String)> {
    let inner = line.strip_prefix("On ")?.strip_suffix(" wrote:")?;
    let (when, who) = inner.rsplit_once(", ")?;
    Some((who.to_owned(), when.to_owned()))
}

fn quoted_blocks(lines: &[&str]) -> Vec<Block> {
    lines
        .iter()
        .map(|line| line.trim_start_matches('>').trim_start())
        .filter(|line| !line.is_empty())
        .map(|line| Block::Paragraph {
            spans: vec![Span::Text(line.to_owned())],
            dir: Dir::Auto,
            style: ParaStyle::default(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::to_html;

    /// Drafts written elsewhere open with every line they have: the one that says whose words are
    /// quoted, an empty one, and a link alone on its line, bold as it was, in mail that looks like
    /// a receipt to the reader. A line set partly in bold, italic or underline stays one line.
    #[test]
    fn a_draft_opens_with_every_line_it_has() {
        let opened = |html: &str| {
            let draft = Draft {
                html: Some(html.to_owned()),
                ..Draft::blank(
                    &mail_domain::testing::identity(),
                    mail_domain::testing::now(),
                )
            };
            to_html(&doc_of(&draft, &[]))
        };
        for (html, want) in [
            (
                "<div>Yes.</div><div><br></div><div>On Mon, 21 Dec 2026 at 10:00, Ada wrote:<br></div>\
                 <blockquote><div>Noon?</div></blockquote>",
                "<p>Yes.</p><p><br></p><p>On Mon, 21 Dec 2026 at 10:00, Ada wrote:</p>\
                 <blockquote><p>Noon?</p></blockquote>",
            ),
            (
                "<p><b><a href=\"https://example.test/\">View order</a></b></p><p>a</p>",
                "<p><a href=\"https://example.test/\"><strong>View order</strong></a></p><p>a</p>",
            ),
            (
                "<div>Some <b>bold</b>, <u>underlined</u> and <s>struck</s> words</div>\
                 <ul><li>say <i>hi</i> now</li></ul><p>a</p>",
                "<p>Some <strong>bold</strong>, <u>underlined</u> and <s>struck</s> words</p>\
                 <ul><li><p>say <em>hi</em> now</p></li></ul><p>a</p>",
            ),
        ] {
            assert_eq!(opened(html), want);
        }
    }
}
