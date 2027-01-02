//! A conversation in a window of its own: "Open in New Window" in the reader's menu and on a
//! row's context menu, and Shift+Enter.
//!
//! The window is the UI kit's (`ui_blitz::open_window_with`): a VirtualDom of its own with the same
//! root contexts `launch` gave the first window, so it reads the same client, which is how either
//! window sees what the other did. It shows
//! the reader and nothing else (`root.rs`). Its consent to remote images starts empty: it is its
//! own reader, holding its own grant (`ui/original/consent.rs`).
//!
//! The call goes through [`Windows`] (`mail_ui_kit::window`, which the reader and the list ask
//! through): the UI kit's event loop unless the window was given one, which is how a test sees what
//! would open: the UI kit's harness has no event loop to open a window on
//! (`OpenWindowError::NoHost`).

mod note;
mod root;

pub use root::{MessageOpen, message_root};

use dioxus::prelude::*;
use mail_domain::{MailboxRole, ThreadId};
use mail_ui_kit::window::{Ask, OpenWindow, Windows};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use ui_blitz::{WindowHandle, WindowSpec};

/// What a window was opened for: the conversation, and the place mail is filed to that it was
/// opened from, which is what its actions go by.
type For = (ThreadId, Option<MailboxRole>);

/// The windows this window has opened, by what for: opening one already open raises it.
/// Held by the window that opened them; a `WindowHandle` is the UI kit's and stays on this thread.
#[derive(Clone, Default)]
pub(in crate::ui) struct Opened(Rc<RefCell<HashMap<For, WindowHandle>>>);

/// Keep the windows this one opens, and, when the program gave none, open them through the UI kit.
/// Called once, from `App`.
pub(in crate::ui) fn use_opened() {
    use_context_provider(Opened::default);
    use_windows();
}

/// Where "Open in New Window" goes when nothing else was given: the UI kit's event loop. A test hands
/// the window a [`Windows`] of its own as a root context, and this leaves it be.
pub(in crate::ui) fn use_windows() {
    use_hook(|| {
        if try_consume_context::<Windows>().is_none() {
            provide_context(Windows(Arc::new(Launched)));
        }
    });
}

/// [`OpenWindow`] as the program has it: the UI kit's event loop, raising a window already open.
struct Launched;

impl OpenWindow for Launched {
    fn open(&self, ask: Ask) {
        open_window(ask);
    }
}

/// The size a conversation's window opens at, in logical pixels.
const SIZE: (u32, u32) = (760, 720);

pub(in crate::ui) use mail_ui_kit::window::raise;

/// Ask the UI kit's event loop for the window, or raise the one already open for it.
fn open_window(ask: Ask) {
    let opened = try_consume_context::<Opened>().unwrap_or_default();
    let key = (ask.thread, ask.place);
    let existing = opened.0.borrow().get(&key).cloned();
    if let Some(handle) = existing.filter(|handle| raise(Some(handle.life()))) {
        handle.focus();
        return;
    }
    let size = ui_blitz::WindowSize::new(SIZE.0, SIZE.1).with_least(420, 360);
    let spec = WindowSpec::new(ask.title, size);
    match ui_blitz::open_window_with(
        spec,
        root::MessageWindow,
        root::MessageWindowProps {
            thread: ask.thread,
            place: ask.place,
        },
    ) {
        Some(handle) => {
            opened.0.borrow_mut().insert(key, handle);
        }
        None => {
            log::warn!("a conversation's window would not open: the app has no event loop to ask");
            mail_ui_kit::motion::tell(
                mail_ui_model::copy::toasts::would_not_open(
                    mail_ui_model::copy::toasts::A_NEW_WINDOW,
                ),
                mail_ui_kit::motion::Follow::Nothing,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_blitz::WindowLife;

    #[test]
    fn a_window_still_there_is_raised_and_a_closed_one_opened_again() {
        const CASES: &[(Option<WindowLife>, bool)] = &[
            (None, false),
            (Some(WindowLife::Opening), true),
            (Some(WindowLife::Open), true),
            (Some(WindowLife::Closed), false),
        ];
        for (life, raised) in CASES {
            assert_eq!(raise(*life), *raised, "{life:?}");
        }
    }
}
