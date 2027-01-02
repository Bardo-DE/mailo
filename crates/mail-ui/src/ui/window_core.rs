//! What every window that reads a conversation sets up the same way: the first window and a
//! conversation's own (`ui/window`).
//!
//! Two hooks, because the Spaces come between them: the keymap has to exist before `use_spaces`
//! takes a default one, and the reply's desk needs the Spaces that call makes.

use super::frame;
use crate::compose::composer::{self, Desk};
use crate::settings::unsaved::{Edits, use_unsaved};
use dioxus::prelude::*;
use mail_ui_kit::space::{Handle, Spaces};
use mail_ui_kit::today::Today;
use mail_ui_kit::view::Shell;
use mail_ui_kit::{actions, appearance::WindowDirs, hover, motion};
use ui_components::prelude::Keys;

/// The handles the first hook makes, which the window's own keys and writes go through.
#[derive(Clone, Copy)]
pub(super) struct WindowCore {
    /// The window's keymap, with mailo's actions in it.
    pub keys: Keys,
}

/// The window's keymap, and the hover previews and motion every window provides once. Call it
/// before `use_spaces`.
pub(super) fn use_window_core() -> WindowCore {
    let keys = actions::use_registered();
    hover::use_hover();
    motion::use_motion_resending(|client, resend| {
        Box::pin(crate::compose::composer::send_again(client, resend))
    });
    mail_ui_kit::frame_selection::use_selections();
    mail_ui_kit::original::use_unopened_links();
    // The composer draws a forwarded message in the reader's frame, which it may not name.
    use_context_provider(|| {
        mail_ui_kit::composing::DrawsPassed(crate::reader::reading::passed_on::draw)
    });
    WindowCore { keys }
}

/// A reply's desk, the spelling dictionaries a test brings, and the follow on the configuration
/// files the other windows write. `handle` is the first window's Spaces menu; another window
/// passes none and only wears the Spaces.
pub(super) fn use_window_desk(
    core: WindowCore,
    shell: Signal<Shell>,
    spaces: Signal<Spaces>,
    handle: Option<Handle>,
    today: Signal<Today>,
    dirs: Option<WindowDirs>,
) -> Desk {
    let desk = composer::use_desk(today, spaces, dirs);
    // A draft the store will not take is asked about before the window closes over it.
    use_unsaved(move || match desk.would_lose() {
        true => Edits::Unsaved,
        false => Edits::Kept,
    });
    composer::use_test_dictionaries();
    frame::use_followed_configuration(shell, spaces, handle, core.keys);
    desk
}
