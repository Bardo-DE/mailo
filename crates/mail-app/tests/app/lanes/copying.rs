//! Copying from a message. A message's body is a frame with a document of its own, so what is
//! selected in it is that document's, not the window's: words dragged over in a sender's HTML or
//! a plain-text message are copied by ⌘C, a right click on them offers Copy, and ⌘A with the
//! keyboard in the message selects the message's words, not every conversation in the list. What
//! the window itself writes, on its panes and in Settings, is copied the same way.

use mail_core::Store;
use mail_core::fixtures::seed;
use mail_ui_model::copy;
use ui_components::base::press::PointerButton;
use ui_components::prelude::{Point, Px};
use ui_harness::Harness;

use super::drive::{Drive, Key, PRIMARY};
use super::look::row;
use super::window::{Window, account, deliver, ms};

/// A security notice laid out as a bulk sender's tool lays one out: `multipart/alternative`, its
/// HTML a `<body style="margin:0;padding:0">` holding flush paragraphs and no centring table.
const NOTICE: &str = include_str!("../../../../mail-logic/tests/fixtures/reader/flush-notice.eml");
const NOTICE_SUBJECT: &str = "Please rotate a key you used";
const PLAIN_SUBJECT: &str = "Plain words";
/// The open message's frame.
const FRAME: &str = ".reader-body article.frame:last-of-type iframe.html";
const MENU: &str = ".ds-menu .ds-menu-item";

async fn letters(store: &Store) {
    deliver(store, "notice", NOTICE).await;
    let plain = format!(
        "From: Ada <ada@example.test>\r\nTo: me@example.test\r\nSubject: {PLAIN_SUBJECT}\r\n\
         Date: {}\r\nMessage-ID: <plain-copy@example.test>\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nFirst line to copy.\r\n\r\nSecond line.\r\n",
        jiff::fmt::rfc2822::to_string(&jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC))
            .expect("a date")
    );
    deliver(store, "plain", &plain).await;
}

/// A point on the first line of the frame's first element matching `selector`, `dx` from the
/// element's left edge, in the window's coordinates.
fn on_line(harness: &Harness, selector: &str, dx: f32) -> Option<Point> {
    let frame = harness.rect(FRAME)?;
    harness.with_doc(|doc| {
        // A selector of this file's that does not parse finds nothing, as a missing one does.
        let iframe = doc.query_selector(FRAME).ok()??;
        let sub = doc.get_node(iframe)?.subdoc()?.inner();
        // The same for the one asked about.
        let found = sub.query_selector(selector).ok()??;
        let rect = sub.get_client_bounding_rect(found)?;
        Some(Point {
            x: Px(frame.origin.x.0 + rect.x as f32 + dx),
            y: Px(frame.origin.y.0 + (rect.y + (rect.height / 2.0).min(10.0)) as f32),
        })
    })
}

/// What the open message's frame has selected.
fn selected(harness: &Harness) -> Option<String> {
    harness.with_doc(|doc| {
        // A selector that does not parse finds no frame, as a missing frame does.
        let iframe = doc.query_selector(FRAME).ok()??;
        doc.get_node(iframe)?.subdoc()?.inner().get_selected_text()
    })
}

/// Open `subject` and wait for its frame's `selector` to be laid out where it is drawn: the
/// pointer moved over the window once, as a person's is, so the frame's layout is the settled one.
fn open(window: &mut Window, subject: &str, selector: &str) {
    window.open_subject(subject);
    let what = format!("{subject:?}'s words are drawn");
    window.until(&what, |h| on_line(h, selector, 0.0).is_some());
    let frame = window.harness.rect(FRAME).expect("the frame");
    window.harness.pointer_move(Point {
        x: Px(frame.origin.x.0 + frame.size.width.0 / 2.0),
        y: Px(frame.origin.y.0 + frame.size.height.0 - 8.0),
    });
    window.harness.advance(ms(300));
}

/// Drag over `selector`'s first line in the open message, from `from` to `to` px into it, and
/// return what the frame then holds selected.
fn drag_over(window: &mut Window, selector: &str, from: f32, to: f32) -> Option<String> {
    let start = on_line(&window.harness, selector, from).expect("drawn");
    let end = on_line(&window.harness, selector, to).expect("drawn");
    window.harness.drag(start, end, 8);
    window.harness.advance(ms(200));
    selected(&window.harness)
}

/// How many rows of the list are picked.
fn picked(harness: &Harness) -> usize {
    (1..=harness.count(".list .ds-thread"))
        .filter(|n| {
            harness
                .attr(&format!("{} .ds-row", row(*n)), "aria-selected")
                .as_deref()
                == Some("true")
        })
        .count()
}

#[test]
fn words_dragged_over_in_a_message_are_copied_by_command_c() {
    crate::lane(async move {
        let mut window = Window::open(letters).await;

        // A sender's HTML, its paragraphs flush with the frame.
        open(&mut window, NOTICE_SUBJECT, "p + p");
        let words = drag_over(&mut window, "p + p", 20.0, 200.0).expect("the drag selects words");
        assert!(words.contains("recently"), "the drag selected {words:?}");
        window.press(&[PRIMARY], Key::Char('c'), 1);
        assert_eq!(window.harness.clipboard_text(), Some(words));

        // A plain-text message, the same way.
        open(&mut window, PLAIN_SUBJECT, "body");
        // The words sit 18 px in, inside the frame's gutter; a drag begins on them, not in it.
        let words = drag_over(&mut window, "body", 19.0, 138.0).expect("the drag selects words");
        assert!(words.starts_with("First"), "the drag selected {words:?}");
        window.press(&[PRIMARY], Key::Char('c'), 1);
        assert_eq!(window.harness.clipboard_text(), Some(words));
    });
}

#[test]
fn a_right_click_on_selected_words_in_a_message_offers_copy() {
    crate::lane(async move {
        let mut window = Window::open(letters).await;
        open(&mut window, NOTICE_SUBJECT, "p + p");
        let words = drag_over(&mut window, "p + p", 20.0, 200.0).expect("the drag selects words");

        let on = on_line(&window.harness, "p + p", 60.0).expect("drawn");
        window.harness.press(on, PointerButton::Secondary);
        // The message's menu: Copy for the selected words, then the headers, the source and the report.
        let copy_row = format!("{MENU}[aria-label=\"{}\"]", copy::menus::COPY);
        window.until("the selection's menu", |h| h.count(&copy_row) == 1);
        assert_eq!(
            window.harness.count(MENU),
            4,
            "Copy, Show All Headers, View Source, Report Phishing"
        );
        window.menu_item(copy::menus::COPY);
        window.until("the menu closes", |h| h.count(MENU) == 0);
        assert_eq!(window.harness.clipboard_text(), Some(words.clone()));
        assert_eq!(
            selected(&window.harness),
            Some(words),
            "the right click let the selection go"
        );

        // With nothing selected, a right click on the words offers no Copy, as before.
        let off = on_line(&window.harness, "p", 20.0).expect("drawn");
        window.harness.click(off);
        window.harness.advance(ms(300));
        assert_eq!(
            selected(&window.harness),
            None,
            "a click kept the selection"
        );
        window.harness.press(off, PointerButton::Secondary);
        window.harness.advance(ms(300));
        assert_eq!(
            window.harness.count(&copy_row),
            0,
            "a Copy with nothing to copy"
        );
        assert_eq!(
            window.harness.count(MENU),
            3,
            "the headers, the source and the report remain"
        );
    });
}

#[test]
fn command_a_in_a_message_selects_its_words_and_not_the_list() {
    crate::lane(async move {
        let mut window = Window::open(letters).await;

        for (subject, selector, first, last) in [
            (NOTICE_SUBJECT, "p", "Hi there,", "The Example Team"),
            (PLAIN_SUBJECT, "body", "First line to copy.", "Second line."),
        ] {
            open(&mut window, subject, selector);
            // A click on the words gives the message the keyboard.
            let on = on_line(&window.harness, selector, 30.0).expect("drawn");
            window.harness.click(on);
            window.harness.advance(ms(300));
            let before = picked(&window.harness);

            window.press(&[PRIMARY], Key::Char('a'), 1);
            // Nothing selected reads as no words, which the assert below names.
            let all = selected(&window.harness).unwrap_or_default();
            assert!(
                all.contains(first) && all.contains(last),
                "⌘A in {subject:?} selected {all:?}"
            );
            assert_eq!(
                picked(&window.harness),
                before,
                "⌘A in a message picked conversations in the list"
            );
            window.press(&[PRIMARY], Key::Char('c'), 1);
            assert_eq!(window.harness.clipboard_text(), Some(all));
        }
    });
}

/// A line of the window's own document: from its first letter to its last, and what it is in.
struct Words {
    from: Point,
    to: Point,
    text: String,
    path: String,
}

/// Every line the window's own document draws, at the points where its words are.
fn words_on(harness: &Harness) -> Vec<Words> {
    harness.with_doc(|doc| {
        let mut out = Vec::new();
        let mut next = vec![(doc.root_element().id, String::new())];
        while let Some((id, over)) = next.pop() {
            let Some(node) = doc.get_node(id) else {
                continue;
            };
            let path = match node.element_data() {
                Some(element) => {
                    let attr = |name: &str| {
                        let found = element.attrs().iter().find(|a| &*a.name.local == name);
                        found.map_or(String::new(), |a| a.value.to_string())
                    };
                    format!(
                        "{over} > {}.{}[{}]",
                        element.name.local,
                        attr("class"),
                        attr("role")
                    )
                }
                None => over,
            };
            let words: String = node
                .children
                .iter()
                .filter_map(|child| doc.get_node(*child))
                .filter(|child| child.is_text_node())
                .map(|child| child.text_content())
                .collect();
            if !words.trim().is_empty()
                && let Some(rect) = doc.get_client_bounding_rect(id)
            {
                let y = (rect.y + (rect.height / 2.0).min(9.0)) as f32;
                // Where the words themselves are pressed: a centred line starts past its box.
                let on: Vec<f32> = (0..rect.width as u32)
                    .map(|dx| rect.x as f32 + dx as f32 + 0.5)
                    .filter(|x| {
                        doc.hit(*x, y)
                            .is_some_and(|hit| hit.is_text && hit.node_id == id)
                    })
                    .collect();
                if let [from, .., to] = on[..] {
                    out.push(Words {
                        from: Point {
                            x: Px(from),
                            y: Px(y),
                        },
                        to: Point {
                            x: Px(to),
                            y: Px(y),
                        },
                        text: words.trim().to_owned(),
                        path: path.clone(),
                    });
                }
            }
            next.extend(
                node.children
                    .iter()
                    .rev()
                    .map(|child| (*child, path.clone())),
            );
        }
        out
    })
}

/// What is pressed rather than read: its words are its name, and a drag on it is no selection.
const PRESSED: [&str; 7] = [
    "> button.",
    "[button]",
    "ds-row",
    "ds-thread",
    "ds-section-header",
    "ds-page-header",
    "ds-popup",
];

/// Drag over every line on `screen`, press ⌘C, then press a word twice, and say which lines gave
/// nothing up.
fn uncopied(harness: &mut Harness, screen: &str) -> Vec<String> {
    let mut failed = Vec::new();
    let lines = words_on(harness);
    assert!(!lines.is_empty(), "nothing is written on {screen}");
    for line in lines {
        if PRESSED.iter().any(|part| line.path.contains(part)) {
            continue;
        }
        harness.set_clipboard_text("");
        harness.drag(line.from, line.to, 8);
        harness.advance(ms(60));
        super::hands::press(harness, &[PRIMARY], Key::Char('c'), 1);
        harness.advance(ms(700));
        let copied = harness.clipboard_text();
        let word = Point {
            x: Px(line.from.x.0 + 3.0),
            y: line.from.y,
        };
        harness.click(word);
        harness.click(word);
        harness.advance(ms(700));
        let twice = harness.with_doc(|doc| doc.get_selected_text());
        if copied.is_none_or(|words| words.trim().is_empty()) || twice.is_none() {
            failed.push(format!("{screen}: {:?} at {}", line.text, line.path));
        }
    }
    failed
}

#[test]
fn every_line_that_is_read_and_not_pressed_can_be_copied() {
    crate::lane(async move {
        let mut window = Window::open(async |store: &Store| {
            letters(store).await;
            let copies = [1, 2].map(|n| mail_domain::RemoteRef::Graph {
                mailbox: "Drafts".to_owned(),
                id: format!("draft-{n}"),
            });
            seed::left_on_the_server(store, &account(), &copies, &seed::Waits::Nothing).await;
        })
        .await;
        window.open_subject(NOTICE_SUBJECT);
        window.harness.advance(ms(600));
        let mut failed = uncopied(&mut window.harness, "a message");

        window.press(&[PRIMARY, Key::Shift], Key::Char('h'), 1);
        window.until("the headers are shown", |h| h.count(".raw-text") == 1);
        window.harness.advance(ms(400));
        failed.extend(uncopied(&mut window.harness, "its headers"));
        window.press(&[], Key::Escape, 1);
        window.until("Escape closes them", |h| h.count(".text-sheet") == 0);

        window.click("[data-place=\"Drafts\"]");
        let note = copy::status::drafts_on_server_only(2);
        window.until("the note over Drafts", |h| {
            h.text_of(".list-note").as_deref() == Some(note.as_str())
        });
        window.harness.advance(ms(400));
        let left = |selector: &str| window.harness.rect(selector).expect("drawn").origin.x.0;
        let (note, title) = (left(".list-note .ds-label"), left(".list-title"));
        assert!(
            (note - title).abs() < 1.0,
            "{note} under a title at {title}"
        );
        failed.extend(uncopied(&mut window.harness, "Drafts"));

        for page in [
            copy::titles::GENERAL,
            copy::titles::ACCOUNTS,
            copy::titles::SPACES,
            copy::titles::COMPOSING,
            copy::titles::VIEWING,
            copy::titles::NOTIFICATIONS,
            copy::titles::PRIVACY,
            copy::titles::JUNK_MAIL,
            copy::titles::RULES,
            copy::titles::KEYBOARD,
        ] {
            window.in_settings(page, |settings| {
                settings.advance(ms(400));
                failed.extend(uncopied(settings, page));
            });
        }
        assert!(failed.is_empty(), "not copied:\n{}", failed.join("\n"));
    });
}
