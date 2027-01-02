//! A conversation in a window of its own, as the parts that ask for one see it: "Open in New Window"
//! on a row's menu and in the reader's, and what answers is the program's ([`Windows`], a root
//! context) and not theirs.

use dioxus::prelude::*;
use mail_domain::{MailboxRole, ThreadId};
use std::sync::Arc;
use ui_blitz::WindowLife;
use ui_components::prelude::Icon;

/// A conversation to open in a window of its own, and the window's title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub thread: ThreadId,
    /// Where mail is filed to that it was opened from ([`crate::bin::filed_shown`]).
    pub place: Option<MailboxRole>,
    /// The conversation's subject.
    pub title: String,
}

/// Whatever opens a conversation's window: the UI kit's event loop in the launched window, a recorder
/// in a test.
pub trait OpenWindow: Send + Sync + 'static {
    /// Open `ask`'s conversation in a window of its own.
    fn open(&self, ask: Ask);
}

/// X/// `open_window_with`. Cloning shares it.
#[derive(Clone)]
pub struct Windows(pub Arc<dyn OpenWindow>);

impl std::fmt::Debug for Windows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Windows")
    }
}

/// Open `thread`, listed in `place`, in a window of its own, titled with its subject. A conversation the client no
/// longer has opens nothing, and so does a window given no [`Windows`].
pub fn open_in_window(thread: ThreadId, place: Option<MailboxRole>) {
    let client = crate::live::client();
    let windows = try_consume_context::<Windows>();
    // The menu that asks closes as it picks, and takes its own tasks with it: the ask is the
    // window's, not the menu's.
    dioxus::core::spawn_forever(async move {
        let Ok(loaded) = client.stored().thread(thread).await else {
            return;
        };
        let ask = Ask {
            thread,
            place,
            title: mail_domain::subject_or_none(&loaded.summary.subject).into_owned(),
        };
        if let Some(windows) = windows {
            windows.0.open(ask);
        }
    });
}

/// What the menu row that opens a conversation in its own window is called.
pub const OPEN_NAME: &str = "Open in New Window";

/// The menu row that opens a conversation in its own window, with the key that does it as
/// `keymap` has it (no key beside it when the keymap binds none).
pub fn menu_item(keymap: &keymap::Keymap) -> crate::menu::MenuItem {
    let shortcut = crate::actions::hint_own(keymap, crate::actions::Own::OpenInWindow);
    crate::menu::MenuItem {
        right: shortcut.map_or(crate::menu::Right::None, crate::menu::Right::Shortcut),
        ..crate::menu::MenuItem::icon(OPEN_KEY, Icon::Window, OPEN_NAME)
    }
}

/// The menu row's key.
pub const OPEN_KEY: &str = "open-window";

/// Whether a window opened earlier is one to raise rather than open again. The Settings and
/// Add Account windows ask the same question.
pub fn raise(life: Option<WindowLife>) -> bool {
    matches!(life, Some(WindowLife::Opening | WindowLife::Open))
}
