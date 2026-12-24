//! The reader: a conversation's messages as the window draws them, and what is drawn from one
//! (the print of it, a receipt, an invitation, the way out of a list, the sender's brand and
//! checks).
//!
//! It sits beside the window's other parts and below the window: it names `mail-ui-kit` and the
//! words of `mail-ui-model`, and no other part, and what it needs another part to do it is handed
//! in as a prop or a seam the kit holds. Like `mail-ui` it names no `mail-store`, and
//! of `mail-core` only its client.

pub mod brand;
pub mod calendar;
pub mod checks;
pub mod invite;
pub mod print;
pub mod reading;
pub mod receipt;
pub mod sender;
pub mod unsubscribe;

/// Space or Return, alone, on something that stands for a button and has the keyboard presses
/// it, as a click does; the key then goes no further, so the reader behind does not scroll. A
/// chord (Primary+Return, which opens a part in its app once Peek is up) is the window's.
pub(crate) fn pressed(event: &dioxus::prelude::KeyboardEvent) -> bool {
    use dioxus::prelude::*;
    event.modifiers().is_empty() && matches!(event.key().to_string().as_str(), " " | "Enter")
}

/// The reader's rules, in the cascade's order: the reader's column, then the invitation card.
/// Layout only; the window lays its own sheet out around it (`mail-ui`'s `style`).
pub const STYLE: &str = include_str!("style/reader.css");
stylance::import_style!(pub(crate) css, "style/reader.css");

/// Classes a rule here names for what is drawn elsewhere, so they are not constants of the
/// drawing code: anyview's card in a tile, the inline reply the composer draws, and the kit's
/// pending words; and Peek's card of anyview's, drawn with that feature on.
const _: &[&str] = &[
    css::anyview_pane,
    css::anyview_pane_media,
    css::inline_reply,
    css::peek_card,
    css::pending,
];
