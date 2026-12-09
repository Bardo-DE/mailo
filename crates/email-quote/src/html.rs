//! The quoted tail of HTML.
//!
//! The markup is read as ammonia serializes it: every element closed or void, every attribute
//! quoted with `"` (so a `"` inside a value is escaped and ` class="` cannot come from inside
//! one), and no comment. Anything else is read as well as it can be and never panics: an element
//! left open ends where the markup does, a stray end tag closes nothing.

use crate::{Limits, attribution};
use std::ops::Range;

/// One node of markup: where it is, and for an element its name, its opening tag and its
/// children.
#[derive(Debug)]
struct Node {
    /// Where it starts: its opening tag, or its first character.
    start: usize,
    /// Where it ends: after its closing tag, or its last character.
    end: usize,
    element: Option<Element>,
    children: Vec<usize>,
}

#[derive(Debug)]
struct Element {
    /// Its name, in lowercase.
    name: String,
    /// Its opening tag, whole.
    tag: Range<usize>,
}

/// The nodes of a document.
#[derive(Debug)]
struct Tree<'a> {
    html: &'a str,
    nodes: Vec<Node>,
}

impl<'a> Tree<'a> {
    fn node(&self, index: usize) -> Option<&Node> {
        self.nodes.get(index)
    }

    fn element(&self, index: usize) -> Option<&Element> {
        self.node(index)?.element.as_ref()
    }

    fn name_is(&self, index: usize, name: &str) -> bool {
        self.element(index)
            .is_some_and(|element| element.name == name)
    }

    /// An element's opening tag, as written.
    fn tag(&self, element: &Element) -> &'a str {
        self.html.get(element.tag.clone()).unwrap_or("")
    }

    /// The classes of an element.
    fn classes(&self, index: usize) -> impl Iterator<Item = &'a str> {
        self.element(index)
            .and_then(|element| attribute(self.tag(element), "class"))
            .unwrap_or("")
            .split_whitespace()
    }
}

/// Elements with no content and no closing tag.
const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Elements whose content is text up to their closing tag, never markup.
const RAW: [&str; 4] = ["style", "script", "textarea", "title"];

/// Elements a fold may be placed inside: blocks that hold blocks. Never a paragraph or a phrase,
/// where a `<details>` would be moved out by the parser and the fold come apart.
const CONTAINERS: [&str; 7] = [
    "body", "div", "section", "article", "main", "center", "font",
];

/// Elements that say nothing on their own when they hold nothing: a line break, or a block whose
/// content is all blank.
const SPACERS: [&str; 5] = ["div", "p", "span", "font", "center"];

/// The classes mail clients put round the message a reply quotes.
const QUOTE_CLASSES: [&str; 4] = [
    "gmail_quote",
    "yahoo_quoted",
    "protonmail_quote",
    "moz-forward-container",
];

/// The classes mail clients put on the line that introduces a quote.
const ATTRIBUTION_CLASSES: [&str; 2] = ["gmail_attr", "moz-cite-prefix"];

/// The ids Outlook puts on the header over the message a reply quotes, which the quoted message
/// follows as siblings rather than inside.
const OUTLOOK_HEADERS: [&str; 2] = ["divRplyFwdMsg", "appendonsend"];

/// Where the quoted tail of `html` is, as the byte range to fold: from the quote, or the line
/// introducing it, to the end of what holds it.
pub(crate) fn tail(html: &str, limits: &Limits) -> Option<Range<usize>> {
    if html.len() > limits.max_input {
        return None;
    }
    let (tree, top) = parse(html, limits.max_depth)?;
    let (start, end) = tail_in(&tree, &top, false)?;
    Some(start..end)
}

/// The nodes of `html`, and the top level's; `None` when it nests past `max_depth`.
fn parse(html: &str, max_depth: usize) -> Option<(Tree<'_>, Vec<usize>)> {
    let mut tree = Tree {
        html,
        nodes: Vec::new(),
    };
    let mut top: Vec<usize> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut at = 0;
    while at < html.len() {
        let rest = html.get(at..)?;
        if !rest.starts_with('<') {
            let end = rest.find('<').map_or(html.len(), |next| at + next);
            push(&mut tree, &mut top, &open, text_node(at, end));
            at = end;
            continue;
        }
        if rest.starts_with("<!--") {
            at = rest.find("-->").map_or(html.len(), |end| at + end + 3);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            at = rest.find('>').map_or(html.len(), |end| at + end + 1);
            continue;
        }
        if let Some(closing) = rest.strip_prefix("</") {
            let name = tag_name(closing);
            let end = rest.find('>').map_or(html.len(), |end| at + end + 1);
            if let Some(depth) = open.iter().rposition(|index| tree.name_is(*index, &name)) {
                for index in open.drain(depth..) {
                    if let Some(node) = tree.nodes.get_mut(index) {
                        node.end = end;
                    }
                }
            }
            at = end;
            continue;
        }
        let after = rest.get(1..)?;
        if !after.starts_with(|c: char| c.is_ascii_alphabetic()) {
            // A `<` that opens nothing is text.
            let end = after.find('<').map_or(html.len(), |next| at + 1 + next);
            push(&mut tree, &mut top, &open, text_node(at, end));
            at = end;
            continue;
        }
        let name = tag_name(after);
        let tag_end = at + tag_length(rest);
        let index = push(
            &mut tree,
            &mut top,
            &open,
            Node {
                start: at,
                end: tag_end,
                element: Some(Element {
                    name: name.clone(),
                    tag: at..tag_end,
                }),
                children: Vec::new(),
            },
        );
        let closed_by_itself = html
            .get(at..tag_end)
            .is_some_and(|written| written.ends_with("/>"));
        if VOID.contains(&name.as_str()) || closed_by_itself {
            at = tag_end;
        } else if RAW.contains(&name.as_str()) {
            let body = html.get(tag_end..)?;
            let close = format!("</{name}");
            // One pass that stops at the first closing tag: a document of many raw elements is
            // read once in all.
            let end = find_ci(body, &close).map_or(html.len(), |found| {
                let from = tag_end + found;
                html.get(from..)
                    .and_then(|tail| tail.find('>'))
                    .map_or(html.len(), |gt| from + gt + 1)
            });
            if let Some(node) = tree.nodes.get_mut(index) {
                node.end = end;
            }
            at = end;
        } else {
            if open.len() >= max_depth {
                return None;
            }
            open.push(index);
            at = tag_end;
        }
    }
    for index in open {
        if let Some(node) = tree.nodes.get_mut(index) {
            node.end = html.len();
        }
    }
    Some((tree, top))
}

fn text_node(start: usize, end: usize) -> Node {
    Node {
        start,
        end,
        element: None,
        children: Vec::new(),
    }
}

/// Add `node` as the last child of the innermost open element, or at the top level.
fn push(tree: &mut Tree<'_>, top: &mut Vec<usize>, open: &[usize], node: Node) -> usize {
    let index = tree.nodes.len();
    tree.nodes.push(node);
    match open.last().and_then(|parent| tree.nodes.get_mut(*parent)) {
        Some(parent) => parent.children.push(index),
        None => top.push(index),
    }
    index
}

/// Where `needle` (ASCII) first occurs in `hay`, ignoring ASCII case.
fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let needle = needle.as_bytes();
    hay.as_bytes()
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

/// The name a tag starts with, in lowercase.
fn tag_name(after_bracket: &str) -> String {
    after_bracket
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
        .collect::<String>()
        .to_ascii_lowercase()
}

/// How long the tag `rest` starts with is, through its `>`, past any `>` inside a quoted value.
fn tag_length(rest: &str) -> usize {
    let mut quote = None;
    for (at, c) in rest.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            (None, '>') => return at + 1,
            _ => {}
        }
    }
    rest.len()
}

/// The value of attribute `name` in `tag`, as the serializer writes it (`name="value"`).
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!(" {name}=\"");
    let start = tag.find(&needle)? + needle.len();
    tag.get(start..)?.split('"').next()
}

/// The text a node holds, its entities for spaces and the markup's own characters read.
fn text_of(tree: &Tree<'_>, index: usize) -> String {
    let Some(node) = tree.node(index) else {
        return String::new();
    };
    match &node.element {
        None => tree
            .html
            .get(node.start..node.end)
            .unwrap_or("")
            .replace("&nbsp;", " ")
            .replace("&#160;", " ")
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'"),
        Some(element) if element.name == "br" => "\n".to_owned(),
        Some(_) => node
            .children
            .iter()
            .map(|child| text_of(tree, *child))
            .collect(),
    }
}

/// Whether a node says nothing: blank text, a line break, or a spacer holding only such.
fn blank(tree: &Tree<'_>, index: usize) -> bool {
    let Some(node) = tree.node(index) else {
        return true;
    };
    match &node.element {
        None => text_of(tree, index).trim().is_empty(),
        Some(element) if matches!(element.name.as_str(), "br" | "wbr") => true,
        Some(element) if SPACERS.contains(&element.name.as_str()) => {
            node.children.iter().all(|child| blank(tree, *child))
        }
        Some(_) => false,
    }
}

/// Whether a node is a quote: a `<blockquote>`, or a block a mail client marks as one.
fn is_quote(tree: &Tree<'_>, index: usize) -> bool {
    tree.name_is(index, "blockquote")
        || tree
            .classes(index)
            .any(|class| QUOTE_CLASSES.contains(&class))
}

/// Whether a node introduces the quote after it: marked so by its client, or a short line ending
/// in "wrote:" or its kin.
fn is_attribution(tree: &Tree<'_>, index: usize) -> bool {
    if tree
        .classes(index)
        .any(|class| ATTRIBUTION_CLASSES.contains(&class))
    {
        return true;
    }
    attribution::is_attribution(&text_of(tree, index))
}

/// Whether a node is Outlook's header over the message it quotes.
fn is_outlook_header(tree: &Tree<'_>, index: usize) -> bool {
    tree.element(index).is_some_and(|element| {
        attribute(tree.tag(element), "id").is_some_and(|id| OUTLOOK_HEADERS.contains(&id))
    })
}

/// The tail among `children`, where `before` says whether something was written before them
/// further out. The last thing said is followed down through the blocks that hold it.
fn tail_in(tree: &Tree<'_>, children: &[usize], before: bool) -> Option<(usize, usize)> {
    let said: Vec<usize> = children
        .iter()
        .copied()
        .filter(|child| !blank(tree, *child))
        .collect();
    let end = tree.node(*children.last()?)?.end;
    // Outlook's header, and everything after it.
    if let Some(at) = said
        .iter()
        .position(|child| is_outlook_header(tree, *child))
    {
        let mut first = at;
        if let Some(previous) = at.checked_sub(1)
            && said
                .get(previous)
                .is_some_and(|node| tree.name_is(*node, "hr"))
        {
            first = previous;
        }
        if before || first > 0 {
            return Some((tree.node(*said.get(first)?)?.start, end));
        }
        return None;
    }
    let (at, &last) = said.iter().enumerate().next_back()?;
    if is_quote(tree, last) {
        let first = match at.checked_sub(1) {
            Some(previous)
                if said
                    .get(previous)
                    .is_some_and(|node| is_attribution(tree, *node)) =>
            {
                previous
            }
            _ => at,
        };
        if before || first > 0 {
            return Some((tree.node(*said.get(first)?)?.start, end));
        }
        return None;
    }
    let element = tree.element(last)?;
    if !CONTAINERS.contains(&element.name.as_str()) {
        return None;
    }
    tail_in(tree, &tree.node(last)?.children, before || at > 0)
}

#[cfg(test)]
mod tests {
    use super::tail;
    use crate::Limits;

    fn html_tail(html: &str) -> Option<(usize, usize)> {
        tail(html, &Limits::default()).map(|range| (range.start, range.end))
    }

    /// Where each html reply's fold starts and ends, as the markup it folds.
    #[test]
    fn an_html_reply_folds_its_quoted_tail_wherever_its_client_put_it() {
        let cases: &[(&str, &str, Option<&str>)] = &[
            ("no quote", "<p>Thanks.</p>", None),
            (
                "gmail",
                "<div dir=\"ltr\">Sounds good.</div><br><div class=\"gmail_quote\"><div class=\"gmail_attr\">On Mon, Ada wrote:<br></div><blockquote>Ten?</blockquote></div>",
                Some(
                    "<div class=\"gmail_quote\"><div class=\"gmail_attr\">On Mon, Ada wrote:<br></div><blockquote>Ten?</blockquote></div>",
                ),
            ),
            (
                "apple, nested in a block",
                "<div>Sounds good.<div><br><blockquote type=\"cite\"><div>On 3 Jun, Ada wrote:</div><div>Ten?</div></blockquote></div></div>",
                Some(
                    "<blockquote type=\"cite\"><div>On 3 Jun, Ada wrote:</div><div>Ten?</div></blockquote>",
                ),
            ),
            (
                "thunderbird, introduced by its prefix",
                "<p>Yes.</p><div class=\"moz-cite-prefix\">On 3/6/26 Ada wrote:<br></div><blockquote type=\"cite\"><p>Ten?</p></blockquote>",
                Some(
                    "<div class=\"moz-cite-prefix\">On 3/6/26 Ada wrote:<br></div><blockquote type=\"cite\"><p>Ten?</p></blockquote>",
                ),
            ),
            (
                "introduced by a line of text",
                "Yes.<br><br>On Mon, Ada &lt;ada@example.test&gt; wrote:<br><blockquote>Ten?</blockquote>\n",
                Some(
                    "On Mon, Ada &lt;ada@example.test&gt; wrote:<br><blockquote>Ten?</blockquote>\n",
                ),
            ),
            (
                "outlook",
                "<div>Fine by me.</div><hr><div id=\"divRplyFwdMsg\"><b>From:</b> Ada</div><div>Ten?</div>",
                Some("<hr><div id=\"divRplyFwdMsg\"><b>From:</b> Ada</div><div>Ten?</div>"),
            ),
            (
                "written under the quote: not a tail",
                "<blockquote>Ten?</blockquote><p>Yes, ten.</p>",
                None,
            ),
            ("nothing but a quote", "<blockquote>Ten?</blockquote>", None),
            (
                "a quote inside a paragraph is left alone",
                "<p>Yes <span><blockquote>Ten?</blockquote></span></p>",
                None,
            ),
            (
                "a style stylesheet's text is not markup",
                "<style>a > b { color: red }</style><p>Yes.</p><blockquote>Ten?</blockquote>",
                Some("<blockquote>Ten?</blockquote>"),
            ),
        ];
        for (case, html, want) in cases {
            let got = html_tail(html).map(|(start, end)| &html[start..end]);
            assert_eq!(got, *want, "{case}");
        }
    }

    /// A hundred thousand nested elements is no tail, not a stack overflow.
    #[test]
    fn markup_nested_past_the_limit_has_no_tail() {
        let deep = format!(
            "<p>Yes.</p>{}<blockquote>Ten?</blockquote>{}",
            "<div>".repeat(100_000),
            "</div>".repeat(100_000)
        );
        assert_eq!(html_tail(&deep), None);
        let limits = Limits {
            max_depth: 2,
            ..Limits::default()
        };
        let html = "<div><div><p>Yes.</p><blockquote>Ten?</blockquote></div></div>";
        assert!(tail(html, &Limits::default()).is_some());
        assert_eq!(tail(html, &limits), None);
    }

    #[test]
    fn markup_past_the_input_limit_has_no_tail() {
        let limits = Limits {
            max_input: 10,
            ..Limits::default()
        };
        assert_eq!(
            tail("<p>Yes.</p><blockquote>Ten?</blockquote>", &limits),
            None
        );
    }

    /// Many raw elements are read in one pass, and hostile shapes do not panic.
    #[test]
    fn hostile_markup_is_read_in_bounded_time_and_never_panics() {
        let styles = "<style>a{}</style>".repeat(50_000);
        assert_eq!(html_tail(&styles), None);
        let unclosed = "<style>".repeat(50_000);
        assert_eq!(html_tail(&unclosed), None);
        for html in [
            "",
            "<",
            "<<<<>>>>",
            "</",
            "</div>",
            "<div",
            "<div class=\"",
            "<!--",
            "<!",
            "<p>\u{1f600}<blockquote>\u{1f600}",
            "<blockquote>x</blockquote>é<blockquote",
        ] {
            let _ = html_tail(html);
        }
    }
}
