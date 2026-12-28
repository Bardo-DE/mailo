//! What a person does to any window (the main one, Settings): wait for what they are looking
//! for, click it, type, press keys. Every wait is for a state, bounded by the machine's time.

use std::time::{Duration, Instant};
use ui_components::prelude::*;
use ui_harness::Harness;

use super::drive::{Drive, Key};
use super::settle::WAIT_BOUND;

pub fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Advance `harness`'s clock a little at a time until `done` holds, letting the store's threads
/// run; fail naming `what` after [`WAIT_BOUND`] of the machine's own time.
pub fn until(harness: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) {
    let deadline = Instant::now() + WAIT_BOUND;
    while Instant::now() < deadline {
        if done(harness) {
            return;
        }
        harness.advance(ms(10));
        std::thread::sleep(ms(1));
    }
    assert!(
        done(harness),
        "{what}\n(banner: {:?}; toast: {:?}; keyboard on: {})\n{}",
        harness.text_of(".ds-inline-banner-body"),
        harness.text_of(".ds-toast-body"),
        keyboard_on(harness),
        harness.html()
    );
}

/// The element with the keyboard, as a selector-like line (`button.ds-x[aria-label="Archive"]`), or
/// where it is not: what a failed wait says, since a key that went nowhere looks like a key never
/// pressed.
fn keyboard_on(harness: &Harness) -> String {
    harness.with_doc(|doc| {
        let Some(id) = doc.get_focussed_node_id() else {
            return "nothing (the document)".to_owned();
        };
        let Some(node) = doc.get_node(id) else {
            return format!("node {id}, no longer in the document");
        };
        let Some(element) = node.element_data() else {
            return format!("node {id}, not an element");
        };
        let attr = |name: &str| {
            element
                .attrs()
                .iter()
                .find(|a| &*a.name.local == name)
                .map(|a| a.value.clone())
        };
        let mut line = element.name.local.to_string();
        if let Some(class) = attr("class") {
            line.push('.');
            line.push_str(&class.split_whitespace().collect::<Vec<_>>().join("."));
        }
        for name in ["role", "aria-label", "aria-selected", "data-key"] {
            if let Some(value) = attr(name) {
                line.push_str(&format!("[{name}={value:?}]"));
            }
        }
        line
    })
}

/// The centre of `selector`, which must be drawn.
pub fn centre(harness: &Harness, selector: &str) -> Point {
    harness
        .centre(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn:\n{}", harness.html()))
}

/// The text of `selector`, or nothing.
pub fn text(harness: &Harness, selector: &str) -> String {
    harness.text_of(selector).unwrap_or_default()
}

/// Click `selector` once it is drawn where it stands and has stopped moving: a page that still
/// scrolls or grows would take the press and leave the release beside it.
pub fn click(harness: &mut Harness, selector: &str) {
    let what = format!("{selector} is drawn and takes a click");
    let drawn = |h: &Harness| h.centre(selector).filter(|at| h.hits(*at, selector));
    let deadline = Instant::now() + WAIT_BOUND;
    let at = loop {
        until(harness, &what, |h| drawn(h).is_some());
        let before = drawn(harness);
        harness.advance(ms(50));
        std::thread::sleep(ms(5));
        match drawn(harness) {
            Some(at) if before == Some(at) => break at,
            _ => assert!(Instant::now() < deadline, "{selector} never stands still"),
        }
    };
    harness.click(at);
    harness.advance(ms(100));
}

/// Type `text` a key at a time, a space as the space bar and a newline as Enter.
pub fn type_text(harness: &mut Harness, text: &str) {
    for c in text.chars() {
        harness.key(match c {
            ' ' => Key::Space,
            '\n' => Key::Enter,
            c => Key::Char(c),
        });
    }
    harness.advance(ms(100));
}

/// Press `key` `times` times with `held` down.
pub fn press(harness: &mut Harness, held: &[Key], key: Key, times: usize) {
    for _ in 0..times {
        harness.chord(held, key);
    }
    harness.advance(ms(100));
}

/// Pick `name` in the open menu once it stands where it is drawn.
pub fn menu_item(harness: &mut Harness, name: &str) {
    let what = format!("a menu offers {name:?}");
    until(harness, &what, |h| {
        super::look::menu_item_of(h, name).is_some()
    });
    crate::row_menu::click_menu_item(harness, name);
    harness.advance(ms(300));
}

/// Open the open menu's submenu `parent` and pick `name` in it: Send ▾ › Send Later › Tomorrow.
pub fn submenu_item(harness: &mut Harness, parent: &str, name: &str) {
    menu_item(harness, parent);
    let what = format!("the {parent:?} submenu offers {name:?}");
    until(harness, &what, |h| {
        super::look::submenu_item_of(h, name).is_some()
    });
    let n = super::look::submenu_item_of(harness, name).unwrap_or_default();
    let list = super::look::SUBMENU_LIST;
    click(harness, &format!("{list} > :nth-child({n})"));
    harness.advance(ms(300));
}

/// Scroll `scroller` with the wheel until `selector` stands inside it, as a person scrolls a
/// long page to what they want. The view is read before it scrolls: Blitz reads a scrolled
/// element's rect as moved up by as far as it has scrolled, though it is drawn where it was.
pub fn scroll_to(harness: &mut Harness, scroller: &str, selector: &str) {
    let what = format!("{selector} and {scroller} are drawn");
    until(harness, &what, |h| {
        h.rect(selector).is_some() && h.rect(scroller).is_some()
    });
    let Some(view) = harness.rect(scroller) else {
        return;
    };
    let (top, bottom) = (view.origin.y.0, view.origin.y.0 + view.size.height.0);
    let at = Point {
        x: Px(view.origin.x.0 + view.size.width.0 / 2.0),
        y: Px(top + 4.0),
    };
    for _ in 0..50 {
        let Some(target) = harness.rect(selector) else {
            return;
        };
        let (from, to) = (target.origin.y.0, target.origin.y.0 + target.size.height.0);
        if from >= top - 0.5 && to <= bottom + 0.5 {
            return;
        }
        // A wheel turned towards the person moves the page up, as on any desktop.
        let step = if to > bottom { -120.0 } else { 120.0 };
        harness.wheel(at, Px(0.0), Px(step));
        harness.advance(ms(20));
    }
}
