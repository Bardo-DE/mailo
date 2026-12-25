//! Report Phishing, asked about: what it does, and whether to block the sender too.

use crate::view::Shell;
use dioxus::prelude::*;
use mail_domain::ThreadId;
use mail_ui_model::copy;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::{Alert, Common, TextLine};

/// Close the alert, reporting nothing.
pub fn close(mut shell: Signal<Shell>) {
    shell.write().reporting = None;
}

/// The alert while a conversation is being reported.
#[component]
pub fn ReportAlert(shell: Signal<Shell>) -> Element {
    let Some(thread) = shell.read().reporting else {
        return rsx! {};
    };
    rsx! {
        Asking { key: "{thread}", thread, shell }
    }
}

#[component]
fn Asking(thread: ThreadId, shell: Signal<Shell>) -> Element {
    // Whose mail Report and Block would block: nobody, and the button is left out, when every
    // message is the person's own.
    let sender = use_resource(move || {
        let client = crate::live::client();
        async move {
            client
                .blocking()
                .who_to_block(thread)
                .await
                // A conversation that cannot be read has nobody to block.
                .ok()
                .flatten()
        }
    });
    let sender = sender.read().clone().flatten();
    let button = |label: &'static str, role, pressed: EventHandler<()>| {
        AlertButton::new(label, role, pressed).with_common(Common {
            aria_label: Some(label.to_owned()),
            ..Common::default()
        })
    };
    // Cancel first: the default, which Return presses and reports nothing.
    let mut buttons = vec![
        button(
            copy::controls::CANCEL,
            AlertRole::Cancel,
            EventHandler::new(move |()| close(shell)),
        ),
        button(
            copy::warnings::REPORT,
            AlertRole::Normal,
            EventHandler::new(move |()| {
                close(shell);
                crate::motion::report_phishing(shell, thread, None);
            }),
        ),
    ];
    if let Some(email) = sender {
        buttons.push(button(
            copy::warnings::REPORT_AND_BLOCK,
            AlertRole::Normal,
            EventHandler::new(move |()| {
                close(shell);
                crate::motion::report_phishing(shell, thread, Some(email.to_string()));
            }),
        ));
    }
    rsx! {
        Alert {
            title: copy::warnings::REPORT_TITLE.to_owned(),
            message: Some(TextLine::from(copy::warnings::REPORT_BODY)),
            style: AlertStyle::Informational,
            buttons,
        }
    }
}
