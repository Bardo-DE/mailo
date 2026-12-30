//! The root of the Settings window: the sidebar and its pages, and the sheets they open.
//!
//! the UI kit gives this VirtualDom the same root contexts as the first window. What the window keeps
//! for itself is made here again: its `Shell` (which page is shown, which sheet is open) and its
//! toast host. An account added or removed the other windows hear from the client; a setting or a
//! key binding it tells them (`ui::configured`). It opens where the main
//! window asked for last ([`mail_ui_kit::settings_at::SettingsAsked`]), a page or an account's page, and turns to
//! each place asked for while it is open.

use super::{SettingsView, Slots};
use dioxus::prelude::*;
use keymap::StandardAction;
use mail_ui_kit::actions::{self, Heard};
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::frame::Frame;
use mail_ui_kit::settings_at::SettingsAsked;
use mail_ui_kit::space::{Recall, Spaces};
use mail_ui_kit::spaces::{Switched, use_spaces};
use mail_ui_kit::style as shared;
use mail_ui_kit::view::{PageId, Shell};

/// The window as the UI kit opens it: the settings watched as the first
/// window's root watches them, then [`SettingsShell`].
pub fn settings_window_with(slots: Slots) -> Element {
    rsx! { Watched { slots } }
}

#[component]
fn Watched(slots: Slots) -> Element {
    mail_ui_kit::prefs::use_window_settings();
    rsx! { SettingsShell { slots } }
}

/// The window as a test drives it: [`SettingsShell`] without the watches on the settings
/// directory.
pub fn settings_root_with(slots: Slots) -> Element {
    rsx! { SettingsShell { slots } }
}

#[component]
fn SettingsShell(slots: Slots) -> Element {
    use_context_provider(|| slots);
    crate::settings::refused::use_refused();
    let guard = crate::settings::unsaved::Guard::use_new();
    use_context_provider(|| guard);
    let waiting = mail_ui_kit::ending::use_ending(mail_ui_kit::ending::Rank::Other, move |then| {
        guard.may_close(move || then())
    });
    let loaded =
        try_consume_context::<mail_core::client::provider::icon::Loaded>().unwrap_or_default();
    let icons = use_signal(|| loaded);
    use_context_provider(|| icons);
    mail_ui_kit::provider_chip::use_fetch_missing(icons);
    mail_ui_kit::host::use_window_host();
    let dirs = try_consume_context::<WindowDirs>();
    let asked = try_consume_context::<SettingsAsked>();
    let first = asked.as_ref().map(SettingsAsked::at).unwrap_or_default();
    let mut shell = use_signal({
        let dirs = dirs.clone();
        move || Shell {
            settings: Some(first.page()),
            settings_account: first.account(),
            spaces_pane: first.spaces_pane(),
            contacts_pane: first.contacts_pane(),
            rules_pane: first.rules_pane(),
            keymap: dirs
                .as_ref()
                .map(|dirs| mail_ui_kit::keymap::load(&dirs.config))
                .unwrap_or_default(),
            ..Shell::default()
        }
    });
    // The labels and the accounts that send, read once the window is up.
    let held = use_resource(move || {
        let client = mail_ui_kit::live::client();
        async move {
            (
                client.query().known_labels().await,
                client.compose().sending_accounts().await,
            )
        }
    });
    use_effect(move || {
        if let Some((labels, accounts)) = held.read().clone() {
            let mut write = shell.write();
            write.labels = labels;
            write.accounts = accounts;
        }
    });
    // Each place the main window asks for while this window is open.
    use_future(move || {
        let asked = asked.clone();
        async move {
            let Some(asked) = asked else { return };
            let mut heard = asked.heard();
            heard.mark_unchanged();
            while heard.changed().await.is_ok() {
                let at = heard.borrow_and_update().clone();
                super::go_to(shell, at);
            }
        }
    });
    // The Spaces, so the frame wears the Space on screen and the Spaces page edits them: a
    // handle of the window's own, which writes each edit (`frame::keep`) for the other windows to
    // read again. It never switches Space but by adding one.
    let handle = use_spaces(
        {
            let dirs = dirs.clone();
            move || {
                dirs.as_ref()
                    .map(mail_ui_kit::space::load)
                    .or_else(try_consume_context::<Spaces>)
                    .unwrap_or_else(|| mail_ui_kit::space::first_run(&[]))
            }
        },
        |spaces: &Spaces| mail_ui_kit::frame::keep(spaces),
        Recall::default,
        |_: Switched<Recall>| {},
    );
    use_context_provider(|| handle);
    let spaces = handle.spaces();
    let _ = mail_ui_kit::prefs::use_prefs(dirs.as_ref());
    mail_ui_kit::hover::use_hover();
    mail_ui_kit::motion::use_motion();
    let keys = mail_ui_kit::actions::use_window_keys();
    // Key bindings and Spaces another window writes; this one tells them its own through
    // `frame::keep` and the Keyboard page. Settings are watched by the root.
    mail_ui_kit::frame::use_followed_configuration(shell, spaces, Some(handle), keys);
    let on_key = move |event: Event<KeyboardData>| {
        let key = event.key().to_string();
        // ⌘Z outside a field does what the toast's Undo does.
        if actions::heard(keys, &event, false) == Some(Heard::Standard(StandardAction::Undo)) {
            mail_ui_kit::motion::key(&key, true, false, shell);
        }
        // Escape with the keyboard outside a pane (on the window itself, or the sidebar) still goes
        // back from a page pushed in a pane; inside one the pane's stack took it.
        if key == "Escape" {
            let (page, rules, signatures) = {
                let shell = shell.read();
                (
                    shell.settings,
                    !shell.rules_pane.is_root(),
                    !shell.signatures_pane.is_root(),
                )
            };
            if page == Some(PageId::RULES) && rules {
                crate::settings::rules::back(shell);
            } else if page == Some(PageId::SIGNATURES) && signatures {
                let mut shell = shell;
                let popped = shell.peek().signatures_pane.popped();
                shell.write().signatures_pane = popped;
            }
        }
        let advanced = !shell.read().account_pane.is_root();
        if key == "Escape" && advanced && shell.read().settings == Some(PageId::ACCOUNT) {
            super::account::back(shell);
        }
        let space_pushed = !shell.read().spaces_pane.is_root();
        if key == "Escape" && space_pushed && shell.read().settings == Some(PageId::SPACES) {
            super::spaces::back(shell, handle);
        }
        let profile_pushed = !shell.read().profiles_pane.path.is_root();
        if key == "Escape" && profile_pushed && shell.read().settings == Some(PageId::PROFILES) {
            super::profiles::back(shell);
        }
        let card_pushed = !shell.read().contacts_pane.is_root();
        if key == "Escape" && card_pushed && shell.read().settings == Some(PageId::CONTACTS) {
            crate::settings::contacts::page::back(shell);
        }
    };

    rsx! {
        Frame { spaces,
            style { {slots.style} }
            div { class: shared::app,
                tabindex: "0",
                onmounted: mail_ui_kit::host::Host::app_mounted,
                onkeydown: on_key,
                SettingsView { shell }
                crate::settings::unsaved::AskBeforeLeaving {}
                crate::settings::refused::SayRefused {}
                mail_ui_kit::ending::AskBeforeQuitting { question: waiting }
                mail_ui_kit::motion::Toast { shell }
            }
        }
    }
}
