//! What Escape does in a text field of Settings: it leaves the field, and nothing else. The
//! keyboard goes to the page, so the field keeps what it holds the way leaving it any other way
//! does, and the next Escape is the page's: back.

use dioxus::html::input_data::keyboard_types::NamedKey;
use dioxus::prelude::*;
use mail_ui_kit::host::Host;

/// Escape leaves the field for the window, whose Escape goes back from the page.
pub fn leave_field(event: KeyboardEvent) {
    if escaped(&event) {
        Host::focus_app();
    }
}

/// [`leave_field`] on a page whose back button the window's Escape does not press: the
/// keyboard goes to `back`, that button.
pub(crate) fn leave_field_for(event: KeyboardEvent, back: &'static str) {
    if escaped(&event) {
        Host::focus_next_frame(back);
    }
}

/// Whether `event` is Escape, which then goes no further.
fn escaped(event: &KeyboardEvent) -> bool {
    let escape = event.key() == Key::Named(NamedKey::Escape);
    if escape {
        event.stop_propagation();
        event.prevent_default();
    }
    escape
}
