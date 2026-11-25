//! Adding an account from the window: "Add account…" from the search bar, the Space's menu ›
//! Accounts, Settings, and the dialog's sign-in again.
//!
//! The add-account window is a window of its own, as Settings is: a separate top-level window,
//! raised when it is already open, that draws the accounts service's accounts sheet with the UI kit's
//! `ui-shell::accounts` parts. The sheet is the accounts service's: its machine
//! (`account_sheet`) says what to draw and asks a provider's sign-in what to do next, and
//! the accounts service's account service runs them in this process (`host`). What is mailo's is the sign-in
//! itself, which looks an address up, signs in in a browser where the address wants one and adds
//! the account to mailo's client (`provider`), and the one mapping between the sheet's values and
//! the UI kit's parts (`map`). `window` is the window, [`Ask`] and [`AddAccountWindows`] the way it is
//! opened.
//!
//! **Straight to the browser** (`direct`). A provider whose accounts sign in with an OAuth redirect
//! needs no window: the Space menu's Add Account and Settings' Add Account… are a menu that
//! names each such provider and signs in with it in the browser, as a sign-in button on the web
//! does, and the dialog signs such an account in again the same way. Other Account…,
//! and every provider that needs a form, is the window.
//!
//! The window is the host on every platform: mailo keeps its own accounts and credentials. Signing
//! in through the desktop's accountd (a "Continue as" offer) is planned, not here yet.

mod map;
mod size;
mod window;

pub(in crate::ui) use mail_ui_kit::add_account::direct::{
    AddMenu, AddPick, DirectSignInWatch, add_from, add_menu, again, offered_redirects, picked,
};
pub use mail_ui_kit::add_account::direct::{DirectSignIns, SignInDirectly};
pub use mail_ui_kit::add_account::{AddAccountWindows, Ask, Join, OpenAddAccount};
pub(in crate::ui) use mail_ui_kit::add_account::{allow_again, open};
pub use window::{Browse, Opened, Wiring, add_account_root};

use std::cell::RefCell;

use dioxus::prelude::*;
use ui_blitz::{WindowHandle, WindowSpec};

/// What the window and its command are called.
pub(in crate::ui) const TITLE: &str = "Add Account";

thread_local! {
    /// The window this app has open, kept so that opening it again raises it. Windows share the
    /// event loop's thread, so every window finds the same one.
    static OPEN: RefCell<Option<WindowHandle>> = const { RefCell::new(None) };
}

/// Ask the UI kit's event loop for the window, or raise the one already open.
pub(super) fn open_window(ask: Ask) {
    let existing = OPEN.with(|open| open.borrow().clone());
    if let Some(handle) = existing.filter(|handle| crate::ui::window::raise(Some(handle.life()))) {
        handle.focus();
        return;
    }
    // Reached only in the launched program: a test's window hands `AddAccountWindows`. The OAuth
    // clients are the ones the program gave the client, as every other sign-in's are.
    let client = mail_ui_kit::live::client();
    let props = window::AddAccountWindowProps {
        wiring: window::Wiring::real(client.clone()),
        prefill: ask.address,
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
mod map_tests;
#[cfg(test)]
mod size_tests;
