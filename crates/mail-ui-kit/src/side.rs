//! Where the sidebar stands: the person's choice, and what the window has room for.
//!
//! In a window with room for it beside the list and the reader the sidebar is a column, put away
//! and brought back by the person. In a narrower one it is put away whatever they chose, and
//! opens over the content until something closes it; nothing done there changes their choice.

use dioxus::prelude::*;
use ui_components::components::chrome::split_view::model::PaneArrangement;

/// The sidebar's standing in one window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Side {
    /// The person's: put away, in a window with room for it.
    hidden: Signal<bool>,
    /// Open over the content, in a window with no room for it.
    over: Signal<bool>,
    /// How the window stands at its width.
    arrangement: Signal<PaneArrangement>,
}

/// The sidebar of a window that opens with it put away when `hidden`. The window has room for it
/// until it says otherwise ([`Side::arrange`]).
pub fn use_side(hidden: bool) -> Side {
    Side {
        hidden: use_signal(move || hidden),
        over: use_signal(|| false),
        arrangement: use_signal(|| PaneArrangement::Beside),
    }
}

impl Side {
    /// How the window stands.
    pub fn arrangement(self) -> PaneArrangement {
        (self.arrangement)()
    }

    /// Whether the sidebar is a column of the window.
    pub fn in_column(self) -> bool {
        self.arrangement() == PaneArrangement::Beside && !(self.hidden)()
    }

    /// Whether it is open over the content.
    pub fn over(self) -> bool {
        self.arrangement() != PaneArrangement::Beside && (self.over)()
    }

    /// Whether it is on screen, either way.
    pub fn shown(self) -> bool {
        self.in_column() || self.over()
    }

    /// The window stands as `arrangement` now. One with room for the sidebar has nothing open
    /// over it.
    pub fn arrange(mut self, arrangement: PaneArrangement) {
        if *self.arrangement.peek() == arrangement {
            return;
        }
        self.arrangement.set(arrangement);
        if arrangement == PaneArrangement::Beside {
            self.close_over();
        }
    }

    /// Show it or put it away: Show Sidebar, Hide Sidebar and their shortcut.
    pub fn toggle(mut self) {
        if *self.arrangement.peek() == PaneArrangement::Beside {
            let hidden = *self.hidden.peek();
            self.hidden.set(!hidden);
        } else {
            let over = *self.over.peek();
            self.over.set(!over);
        }
    }

    /// Show it.
    pub fn show(mut self) {
        if *self.arrangement.peek() == PaneArrangement::Beside {
            self.hidden.set(false);
        } else {
            self.over.set(true);
        }
    }

    /// Close it where it is over the content.
    pub fn close_over(mut self) {
        if *self.over.peek() {
            self.over.set(false);
        }
    }

    /// The column was folded or opened by hand, at its divider: the person's choice, in a window
    /// that has room for it. A window with none folds it by itself, which chooses nothing.
    pub fn folded(mut self, shown: bool) {
        if *self.arrangement.peek() == PaneArrangement::Beside {
            self.hidden.set(!shown);
        }
    }
}
