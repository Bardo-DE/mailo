//! The alert a new message gets when there is no account to send it from: the pencil, ⌘N and
//! ⌘K's Compose all start one, and with no account each would otherwise do nothing at all.

use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;

use dioxus::prelude::*;

use mail_ui_kit::view::Shell;
use mail_ui_model::copy;

/// "No Account to Send From", with Add Account… and Cancel.
#[component]
pub(super) fn NoAccountAlert(shell: Signal<Shell>) -> Element {
    let mut shell = shell;
    rsx! {
        Alert {
            title: "No Account to Send From".to_owned(),
            message: Some(TextLine::from("Add an account to write a message.")),
            style: AlertStyle::Warning,
            buttons: vec![
                AlertButton::new("Add Account\u{2026}", AlertRole::Normal, EventHandler::new(move |()| {
                    shell.write().no_account = false;
                    crate::ui::add_account::open_here();
                })),
                AlertButton::new(copy::controls::CANCEL, AlertRole::Cancel, EventHandler::new(move |()| {
                    shell.write().no_account = false;
                })),
            ],
        }
    }
}
