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

        window.harness.resize_window(Extent::new(1200, 800));
        window.until("the person's sidebar is back in its column", |h| {
            h.count(PINNED) == 1 && h.count(DRAWN_OVER) == 0 && h.count(".ds-edge-catch") == 0
        });
    });
}
