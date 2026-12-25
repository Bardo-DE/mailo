//! Lane 23: a window too narrow for the list and the reader side by side. It shows one of them at
//! a time, with Back from the reader, and the sidebar is put away and opens over them.

use mail_ui_model::copy;
use ui_blitz::Extent;
use ui_harness::Harness;

use super::drive::{Drive, Key};
use super::seed::INBOX;
use super::triage::picked;
use super::window::Window;

/// The list's scroller, which holds the list's keyboard.
const LIST: &str = ".list .ds-virtual-list";
/// The reader's way back to the list.
const BACK: &str = ".back-bar button";
/// The sidebar, in its column.
const PINNED: &str = ".side[*|data-side=\"shown\"]";
/// The sidebar, open over the content.
const DRAWN_OVER: &str = ".side[*|data-side=\"peek\"]";

/// The sidebar's list of places.
const PLACES: &str = ".side .ds-list[*|aria-label=\"Places\"]";

/// Whether what `selector` names is on screen and takes the pointer.
fn on_screen(harness: &Harness, selector: &str) -> bool {
    harness
        .centre(selector)
        .is_some_and(|at| harness.hits(at, selector))
}

#[test]
fn a_narrow_window_shows_one_pane_and_the_sidebar_opens_over_it() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.until("the sidebar is in its column", |h| h.count(PINNED) == 1);

        window.harness.resize_window(Extent::new(480, 700));
        window.until("the list alone, the sidebar put away", |h| {
            h.count(PINNED) == 0 && on_screen(h, LIST) && h.count(BACK) == 0
        });

        window.open_subject(INBOX[0].1);
        window.until("the reader alone, with a way back", |h| {
            on_screen(h, BACK) && !on_screen(h, LIST)
        });
        window.click(BACK);
        window.until("the list again, the keyboard on it", |h| {
            on_screen(h, LIST) && h.count(BACK) == 0 && h.is_focused(LIST)
        });
        assert_eq!(picked(&window).len(), 1, "the row left stays selected");

        window.press(&[], Key::Down, 1);
        window.until("an arrow only stands on the next row", |h| {
            on_screen(h, LIST) && h.count(BACK) == 0
        });
        assert_eq!(picked(&window), [2]);
        window.press(&[], Key::Enter, 1);
        window.until("Return opens it", |h| on_screen(h, BACK));
        window.click(BACK);
        window.until("the list once more", |h| on_screen(h, LIST));

        let show = format!("[*|aria-label=\"{}\"]", copy::aria::SHOW_SIDEBAR);
        window.click(&show);
        window.until("the sidebar opens over the list", |h| {
            on_screen(h, DRAWN_OVER)
        });
        window.press(&[], Key::Escape, 1);
        window.until("Escape closes it", |h| h.count(DRAWN_OVER) == 0);
        window.click(&show);
        window.until("the button opens it again", |h| on_screen(h, DRAWN_OVER));
        window.click(".side [*|data-place=\"Inbox\"]");
        window.until("choosing the place it is at closes it", |h| {
            h.count(DRAWN_OVER) == 0
        });
        window.click(&show);
        window.until("and it opens once more", |h| on_screen(h, DRAWN_OVER));
        for _ in 0..8 {
            if window.harness.is_focused(PLACES) {
                break;
            }
            window.press(&[], Key::Tab, 1);
        }
        window.press(&[], Key::Down, 1);
        window.until("an arrow moves to the next place, the sidebar open", |h| {
            h.count(".side [*|data-place=\"Inbox\"][*|aria-selected=\"false\"]") == 1
                && on_screen(h, DRAWN_OVER)
        });
        window.press(&[], Key::Enter, 1);
        window.until("Return chooses it and closes", |h| h.count(DRAWN_OVER) == 0);
        window.click(&show);
        window.until("open again", |h| on_screen(h, DRAWN_OVER));

        window.harness.resize_window(Extent::new(1200, 800));
        window.until("the person's sidebar is back in its column", |h| {
            h.count(PINNED) == 1 && h.count(DRAWN_OVER) == 0 && h.count(".ds-edge-catch") == 0
        });
    });
}

/// The keyboard starts on the window, not on the list: `j` and Return read a message all the same.
#[test]
fn a_letter_and_return_open_a_message_with_the_keyboard_on_the_window() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.harness.resize_window(Extent::new(480, 700));
        window.until("the list alone", |h| {
            h.count(PINNED) == 0 && on_screen(h, LIST)
        });
        window.press(&[], Key::Char('j'), 1);
        window.until("a row is stood on", |h| {
            h.count(".list .ds-row[*|aria-selected=\"true\"]") == 1
        });
        assert_eq!(window.harness.count(BACK), 0, "nothing opened yet");
        window.press(&[], Key::Enter, 1);
        window.until("Return opens it", |h| on_screen(h, BACK));
    });
}
