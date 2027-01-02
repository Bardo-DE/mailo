//! What a conversation puts up over the window that shows it: Peek, a message's source, and the
//! questions its actions ask first.
//!
//! One list for every window with a reader in it, so nothing a conversation offers can be offered
//! where there is nothing to draw it, and the keys it takes are the same in each.

use dioxus::prelude::*;
use mail_ui_kit::view::Shell;
use ui_components::prelude::Keys;

/// Whichever of them is up.
#[component]
pub fn ReaderSheets(shell: Signal<Shell>) -> Element {
    rsx! {
        if shell.read().preview().is_some() {
            super::reading::PeekView { shell }
        }
        if shell.read().link_question.is_some() {
            mail_ui_kit::original::LinkAlert { shell }
        }
        if shell.read().reporting.is_some() {
            mail_ui_kit::phishing::ReportAlert { shell }
        }
        if shell.read().destroying.is_some() {
            mail_ui_kit::destroy::DestroyAlert { shell }
        }
        if shell.read().clearing == mail_ui_kit::history::Clearing::Asked {
            mail_ui_kit::history::ClearHistoryAlert { shell }
        }
        if shell.read().raw().is_some() {
            super::reading::RawSheet { shell }
        }
    }
}

/// A key while one of them is up: Peek's own keys while it is open, and for the rest Escape, which
/// cancels it. Whether one was up: then no key reaches the mail behind it.
pub fn sheet_key(mut shell: Signal<Shell>, keys: Keys, event: &KeyboardEvent) -> bool {
    if shell.peek().preview().is_some() {
        super::reading::peek_key(shell, keys, event);
        return true;
    }
    let (destroying, link, reporting, raw) = {
        let shell = shell.peek();
        (
            shell.destroying.is_some(),
            shell.link_question.is_some(),
            shell.reporting.is_some(),
            shell.raw().is_some(),
        )
    };
    let escaped = event.key().to_string() == "Escape";
    match (destroying, link, reporting, raw) {
        (true, ..) if escaped => mail_ui_kit::destroy::close(shell),
        (_, true, ..) if escaped => shell.write().link_question = None,
        (_, _, true, _) if escaped => mail_ui_kit::phishing::close(shell),
        (_, _, _, true) if escaped => super::reading::close_raw(shell),
        _ => {}
    }
    destroying || link || reporting || raw
}
