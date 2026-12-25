//! Lane 22: what a screen reader is told. The window's accessibility tree, read as the platform's
//! adapter reads it (`accesskit_consumer`): the rows of the list, which one is selected, the open
//! message, the composer and the controls.

use accesskit::Role;
use accesskit_consumer::{NodeRef, Tree, common_filter};
use ui_harness::Harness;

use super::body::composing;
use super::drive::Key;
use super::hands::ms;
use super::window::{INBOX, Window, deliver, hours_ago};

/// The tree the window would hand the system now.
fn tree(harness: &Harness) -> Tree {
    Tree::new(harness.with_doc(|doc| doc.build_accessibility_tree()), true)
}

/// Every node a screen reader walks to, top to bottom.
fn nodes(tree: &Tree) -> Vec<NodeRef<'_>> {
    let mut out = Vec::new();
    let mut stack = vec![tree.state().root()];
    while let Some(node) = stack.pop() {
        out.push(node);
        stack.extend(node.filtered_children(common_filter).rev());
    }
    out
}

/// What is read out for `node`: its name and its value.
fn said(node: &NodeRef<'_>) -> String {
    [node.label(), node.value()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether anything a screen reader walks to says `words`.
fn readable(tree: &Tree, words: &str) -> bool {
    nodes(tree).iter().any(|node| said(node).contains(words))
}

/// The list's row whose name holds `subject`.
fn row<'a>(tree: &'a Tree, subject: &str) -> NodeRef<'a> {
    nodes(tree)
        .into_iter()
        .find(|node| node.role() == Role::ListBoxOption && said(node).contains(subject))
        .unwrap_or_else(|| panic!("no row of the tree names {subject:?}"))
}

/// Whether `node` has a name, or words under it that a name could be made of.
fn has_words(node: &NodeRef<'_>) -> bool {
    node.label().is_some_and(|label| !label.trim().is_empty())
        || node.children().any(|child| {
            (child.role() == Role::TextRun
                && child.value().is_some_and(|words| !words.trim().is_empty()))
                || has_words(&child)
        })
}

#[test]
fn each_row_is_named_with_its_state_sender_and_subject() {
    crate::lane(async move {
        let window = Window::open(async |store| {
            let raw = format!(
                "From: Files <files@example.test>\r\nTo: me@example.test\r\n\
                 Subject: The signed contract\r\nDate: {}\r\n\
                 Message-ID: <filed@example.test>\r\n\
                 Content-Type: multipart/mixed; boundary=b\r\n\r\n\
                 --b\r\nContent-Type: text/plain\r\n\r\nHere.\r\n\
                 --b\r\nContent-Type: application/pdf\r\n\
                 Content-Disposition: attachment; filename=contract.pdf\r\n\r\n%PDF\r\n--b--\r\n",
                hours_ago(0)
            );
            deliver(store, "filed", &raw).await;
        })
        .await;
        let tree = tree(&window.harness);
        for (_, subject) in INBOX {
            let name = said(&row(&tree, subject));
            assert!(name.contains("unread"), "{name}");
        }
        let filed = said(&row(&tree, "The signed contract"));
        assert!(filed.starts_with("Files, "), "{filed}");
        assert!(filed.contains("has attachments"), "{filed}");
    });
}

#[test]
fn each_row_says_where_it_stands_and_of_how_many() {
    crate::lane(async move {
        let window = Window::open(async |_| {}).await;
        let tree = tree(&window.harness);
        let row = row(&tree, INBOX[0].1);
        assert_eq!(
            (row.position_in_set(), row.size_of_set()),
            (Some(0), Some(INBOX.len()))
        );
    });
}

#[test]
fn the_selected_row_is_marked_selected_as_the_keys_move() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.press(&[], Key::Char('j'), 1);
        window.press(&[], Key::Char('j'), 1);
        window.harness.advance(ms(300));
        let tree = tree(&window.harness);
        let selected: Vec<String> = nodes(&tree)
            .iter()
            // The sidebar's place is selected as well, in a list of its own.
            .filter(|node| node.role() == Role::ListBoxOption && node.is_selected() == Some(true))
            .map(said)
            .filter(|name| INBOX.iter().any(|(_, subject)| name.contains(subject)))
            .collect();
        assert_eq!(selected.len(), 1, "{selected:?}");
    });
}

#[test]
fn the_focus_follows_the_selected_row() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.press(&[], Key::Char('j'), 1);
        window.press(&[], Key::Char('j'), 1);
        window.harness.advance(ms(300));
        let tree = tree(&window.harness);
        let focused = tree.state().focus().expect("something has the focus");
        assert_eq!(focused.is_selected(), Some(true), "{}", said(&focused));
    });
}

#[test]
fn the_open_messages_subject_is_readable_as_a_heading() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.open_subject(INBOX[0].1);
        let tree = tree(&window.harness);
        assert!(
            nodes(&tree)
                .iter()
                .any(|node| node.role() == Role::Heading && said(node).contains(INBOX[0].1)),
            "no heading says the subject"
        );
    });
}

#[test]
fn the_open_messages_body_is_readable() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.open_subject(INBOX[0].1);
        window.harness.advance(ms(600));
        let tree = tree(&window.harness);
        assert!(
            readable(&tree, &format!("The body of {}", INBOX[0].1)),
            "the message's words are nowhere in the tree"
        );
    });
}

#[test]
fn the_composers_body_is_a_named_text_box() {
    crate::lane(async move {
        let window = composing().await;
        let tree = tree(&window.harness);
        assert!(
            nodes(&tree)
                .iter()
                .any(|node| node.role() == Role::TextInput
                    && node.label().as_deref() == Some("Message")),
            "no text box is called Message"
        );
    });
}

#[test]
fn what_is_written_in_the_composer_is_readable() {
    crate::lane(async move {
        let mut window = composing().await;
        window.type_text("Meet at noon");
        window.harness.advance(ms(100));
        let tree = tree(&window.harness);
        assert!(readable(&tree, "Meet at noon"));
    });
}

#[test]
fn what_is_typed_in_a_one_line_field_is_readable() {
    crate::lane(async move {
        let mut window = composing().await;
        window.click(".c-title input");
        window.type_text("Friday slides");
        window.harness.advance(ms(100));
        let tree = tree(&window.harness);
        assert!(readable(&tree, "Friday slides"));
    });
}

/// What mailo draws gives every button something to be called by: a label, or words.
#[test]
fn every_button_has_a_label_or_words() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.open_subject(INBOX[0].1);
        let reading = tree(&window.harness);
        let mute = |tree: &Tree| {
            nodes(tree)
                .iter()
                .filter(|node| node.role() == Role::Button && !has_words(node))
                .count()
        };
        assert_eq!(mute(&reading), 0, "while reading");
        window.press(&[], Key::Char('c'), 1);
        window.until("c opens a composer", |h| h.count(".cpage .c-body") == 1);
        assert_eq!(mute(&tree(&window.harness)), 0, "while writing");
    });
}

#[test]
fn every_button_is_named_in_the_tree() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.open_subject(INBOX[0].1);
        let tree = tree(&window.harness);
        let nameless = nodes(&tree)
            .iter()
            .filter(|node| {
                node.role() == Role::Button
                    && node.label().is_none_or(|label| label.trim().is_empty())
            })
            .count();
        assert_eq!(nameless, 0, "buttons with no name");
    });
}
