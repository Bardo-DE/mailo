//! Bringing up the search panel: ⌘K, or a press on the list's search; and ⌘F, which brings it up
//! over the open message.

use crate::view::{Bar, Shell};
use dioxus::prelude::*;

/// The panel's field, for the host to put the keyboard in.
pub const FIELD: &str = ".ds-search-card input";

/// ⌘K, or a press on the toolbar's search: the panel up over the search there is, and the
/// keyboard in its field with the text selected, so the first key typed replaces it. A folder
/// or label picker that is open goes.
pub fn summon(shell: Signal<Shell>) {
    keeping_picked(shell, Shell::open_bar);
    crate::host::Host::focus_all(FIELD);
}

/// Search… on something: the panel up with `term`, the search for it, already in its field, and the
/// keyboard after it for more. It is a search of its own, in place of the one there was.
pub fn summon_for(shell: Signal<Shell>, term: &str) {
    keeping_picked(shell, |shell| {
        shell.open_bar();
        shell.search_for(format!("{term} "));
    });
    crate::host::Host::focus_next_frame(FIELD);
}

/// ⌘F: the panel up over the open message, finding in it ([`Shell::find_in_message`]), and the
/// keyboard in its field with the text selected. With no message open, or a message being
/// written, nothing is done and it is `false`.
pub fn summon_message(shell: Signal<Shell>) -> bool {
    let taken = keeping_picked(shell, Shell::find_in_message);
    if taken {
        crate::host::Host::focus_all(FIELD);
    }
    taken
}

/// Bring the card up with `up`. A card that was down keeps what is picked in the list as it
/// stands, before anything typed narrows it ([`BarOpen::picked`](crate::view::BarOpen::picked)).
fn keeping_picked<T>(mut shell: Signal<Shell>, up: impl FnOnce(&mut Shell) -> T) -> T {
    let was_down = shell.peek().bar == Bar::Closed;
    let picked = shell.peek().picked.chosen(&crate::motion::drawn_order());
    let done = up(&mut shell.write());
    if was_down && let Bar::Open(open) = &mut shell.write().bar {
        open.picked = picked;
    }
    done
}
