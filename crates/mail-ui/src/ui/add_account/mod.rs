//! Adding an account from the window: "Add account…" from the search bar, the Space's menu ›
//! Accounts, Settings, and the dialog's sign-in again.
//!
//! The Add Account window is a window of its own, as Settings is: a separate top-level window,
//! raised when it is already open. What the sheet does is `mail_ui_model::add_account`'s: a flow
//! from step to step, and the lookup, the sign-in and the add it asks for. Here are the window
//! that runs it (`window`), the steps drawn (`steps`), and how big it is (`size`); [`Ask`] and
//! [`AddAccountWindows`] are the way it is opened.
//!
//! **Straight to the browser** (`direct`). A provider whose accounts sign in with an OAuth redirect
//! needs no window: Add Account is a menu of the providers, wherever it stands, and a pick of
//! such a one signs in with it in the browser, as a sign-in button on the web does; the dialog
//! signs such an account in again the same way. Every provider that needs a form is the window,
//! opened at that form.

mod size;
mod steps;
mod window;

pub(in crate::ui) use mail_ui_kit::add_account::direct::{
    AddMenu, AddPick, DirectSignInWatch, add_from, again, picked,
};
pub use mail_ui_kit::add_account::direct::{DirectSignIns, SignInDirectly};
pub use mail_ui_kit::add_account::{AddAccountWindows, Ask, Join, OpenAddAccount};
pub(in crate::ui) use mail_ui_kit::add_account::{allow_again, open};
pub use window::{Browse, Opened, Wiring, add_account_root};

use std::cell::RefCell;

use dioxus::prelude::*;
use tokio::sync::watch;
use ui_blitz::{WindowHandle, WindowSpec};

/// What the window and its command are called.
pub(in crate::ui) const TITLE: &str = mail_ui_model::copy::titles::ADD_ACCOUNT;

thread_local! {
    /// The window this app has open, kept so that opening it again raises it. Windows share the
    /// event loop's thread, so every window finds the same one.
    static OPEN: RefCell<Option<WindowHandle>> = const { RefCell::new(None) };
    /// What was asked for since, of the window already open: the provider to show, and the
    /// Space its account joins.
    static ASKED: watch::Sender<Ask> = watch::channel(Ask::default()).0;
}

/// What is asked of this window from now on, while it is open.
fn asked_since() -> watch::Receiver<Ask> {
    ASKED.with(watch::Sender::subscribe)
}

/// Tell the window already open what is asked of it.
fn hand_over(ask: Ask) {
    ASKED.with(|asked| asked.send_replace(ask));
}

/// Ask the UI kit's event loop for the window, or raise the one already open.
pub(super) fn open_window(ask: Ask) {
    let existing = OPEN.with(|open| open.borrow().clone());
    if let Some(handle) = existing.filter(|handle| crate::ui::window::raise(Some(handle.life()))) {
        if ask.provider.is_some() || ask.address.is_some() {
            hand_over(ask);
        }
        handle.focus();
        return;
    }
    // Reached only in the launched program: a test's window hands `AddAccountWindows`. The OAuth
    // clients are the ones the program gave the client, as every other sign-in's are.
    let client = mail_ui_kit::live::client();
    let props = window::AddAccountWindowProps {
        wiring: window::Wiring::real(client.clone()),
        prefill: ask.address,
        provider: ask.provider,
        join: ask.join,
    };
    // It opens at the size of the list, its first step, fitted to the screen (`size`).
    let screen = try_consume_context::<ui_blitz::AppHandle>().and_then(|app| app.screen_extent());
    let spec = WindowSpec::new(TITLE, size::opening(screen));
    match ui_blitz::open_window_with(spec, window::AddAccountWindow, props) {
        Some(handle) => OPEN.with(|open| *open.borrow_mut() = Some(handle)),
        None => {
            log::warn!("the Add Account window would not open: the app has no event loop to ask");
            mail_ui_kit::motion::tell(
                mail_ui_model::copy::toasts::would_not_open(TITLE),
                mail_ui_kit::motion::Follow::Nothing,
            );
        }
    }
}

#[cfg(test)]
mod hand_over_tests;
#[cfg(test)]
mod size_tests;
