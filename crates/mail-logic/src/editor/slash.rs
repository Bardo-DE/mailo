//! The `/` menu: turn a line into a paragraph kind, or insert an object.
//!
//! Filtering is prefix on the name, then prefix on a keyword, then the caller's fuzzy match
//! (best first, as indices into the labels it is given). An empty query lists the whole menu, in
//! catalog order.

use crate::editor::doc::{Check, Level, ParaKind};

/// What choosing the item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Turn the current paragraph into this kind. This is the Turn into menu.
    Turn(ParaKind),
    /// Insert a divider.
    Divider,
    /// Insert an image.
    Image,
    /// Attach a file.
    Attachment,
    /// Insert the signature separator.
    Signature,
    /// Insert the thanks snippet.
    Snippet,
    /// Insert today's date. The wording is the caller's: this crate does not read a clock.
    Date,
}

/// One row of the slash menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    /// The row's name.
    pub name: &'static str,
    /// Extra words the filter treats as names.
    pub keywords: &'static [&'static str],
    /// Icon name for the tile.
    pub icon: &'static str,
    /// The Markdown that does the same as you type, shown at the row's right. Often empty.
    pub markdown: &'static str,
    /// What the row does.
    pub action: Action,
}

const ITEMS: &[Item] = &[
    Item {
        name: "Text",
        keywords: &["paragraph", "plain"],
        icon: "type",
        markdown: "",
        action: Action::Turn(ParaKind::Paragraph),
    },
    Item {
        name: "Heading 1",
        keywords: &["h1", "title", "heading"],
        icon: "heading-1",
        markdown: "#",
        action: Action::Turn(ParaKind::Heading(Level::One)),
    },
    Item {
        name: "Heading 2",
        keywords: &["h2", "subheading", "heading"],
        icon: "heading-2",
        markdown: "##",
        action: Action::Turn(ParaKind::Heading(Level::Two)),
    },
    Item {
        name: "Heading 3",
        keywords: &["h3", "heading"],
        icon: "heading-3",
        markdown: "###",
        action: Action::Turn(ParaKind::Heading(Level::Three)),
    },
    Item {
        name: "Bullet list",
        keywords: &["ul", "list", "bullet"],
        icon: "list",
        markdown: "-",
        action: Action::Turn(ParaKind::Bullet),
    },
    Item {
        name: "Numbered list",
        keywords: &["ol", "list", "number"],
        icon: "list-ordered",
        markdown: "1.",
        action: Action::Turn(ParaKind::Numbered),
    },
    Item {
        name: "To-do",
        keywords: &["todo", "task", "checkbox"],
        icon: "check-square",
        markdown: "[]",
        action: Action::Turn(ParaKind::Todo(Check::Open)),
    },
    Item {
        name: "Quote",
        keywords: &["blockquote"],
        icon: "quote",
        markdown: ">",
        action: Action::Turn(ParaKind::Quote),
    },
    Item {
        name: "Code",
        keywords: &["pre", "monospace"],
        icon: "code",
        markdown: "```",
        action: Action::Turn(ParaKind::Code),
    },
    Item {
        name: "Divider",
        keywords: &["hr", "line", "rule"],
        icon: "minus",
        markdown: "---",
        action: Action::Divider,
    },
    Item {
        name: "Image",
        keywords: &["picture", "photo", "img"],
        icon: "image",
        markdown: "",
        action: Action::Image,
    },
    Item {
        name: "Attachment",
        keywords: &["file", "attach"],
        icon: "paperclip",
        markdown: "",
        action: Action::Attachment,
    },
    Item {
        name: "Signature",
        keywords: &["sign"],
        icon: "signature",
        markdown: "",
        action: Action::Signature,
    },
    Item {
        name: "Snippet",
        keywords: &["thanks", "snippet"],
        icon: "pen",
        markdown: "",
        action: Action::Snippet,
    },
    Item {
        name: "Date",
        keywords: &["today", "time"],
        icon: "calendar",
        markdown: "",
        action: Action::Date,
    },
];

/// The whole menu, in catalog order.
pub fn catalog() -> &'static [Item] {
    ITEMS
}

/// The same rows restricted to paragraph kinds. This is Turn into.
pub fn turn_into() -> Vec<&'static Item> {
    ITEMS
        .iter()
        .filter(|item| matches!(item.action, Action::Turn(_)))
        .collect()
}

/// Items matching `query`.
///
/// An empty query is the whole catalog. Otherwise names that start with the query come
/// first, then keywords that start with it, then `fuzzy` on the name and keywords: it takes the
/// query and one label per item, and returns the indices that match, best first.
pub fn filter(query: &str, fuzzy: impl FnOnce(&str, &[&str]) -> Vec<usize>) -> Vec<&'static Item> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return ITEMS.iter().collect();
    }
    let mut out = Vec::new();
    let mut seen = vec![false; ITEMS.len()];
    for (index, item) in ITEMS.iter().enumerate() {
        if item.name.to_lowercase().starts_with(&query) {
            out.push(item);
            seen[index] = true;
        }
    }
    for (index, item) in ITEMS.iter().enumerate() {
        if seen[index] {
            continue;
        }
        if item
            .keywords
            .iter()
            .any(|keyword| keyword.to_lowercase().starts_with(&query))
        {
            out.push(item);
            seen[index] = true;
        }
    }
    let labels: Vec<String> = ITEMS
        .iter()
        .map(|item| {
            let mut label = item.name.to_owned();
            for keyword in item.keywords {
                label.push(' ');
                label.push_str(keyword);
            }
            label
        })
        .collect();
    let haystacks: Vec<&str> = labels.iter().map(String::as_str).collect();
    for index in fuzzy(&query, &haystacks) {
        if !seen[index] {
            out.push(&ITEMS[index]);
            seen[index] = true;
        }
    }
    out
}

/// The thanks snippet. The date is not here: writing "today" needs a clock the caller has.
pub const SNIPPET: &str = "Thanks for the quick reply — ";
