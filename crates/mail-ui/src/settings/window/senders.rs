//! The lists of senders Settings keeps: the field that adds to one, and the blocked senders'
//! page. An entry is an address or an `@domain` (`mail_domain::SenderPattern`).

use crate::settings::css;
use crate::settings::field::leave_field_for;
use dioxus::html::input_data::keyboard_types::NamedKey;
use dioxus::prelude::*;
use mail_core::client::rules::block::{Listed, On};
use mail_domain::{PatternError, SenderPattern};
use mail_ui_kit::common::Problem;
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// The row that adds a sender to a list: a field, checked as it is typed, and Add. `label` names
/// the Add button for the list it adds to. `onadd` is handed an entry that reads as one; `refused`
/// is why the last was not taken, which the field shows.
#[component]
pub fn AddSender(
    label: &'static str,
    back: &'static str,
    typed: Signal<String>,
    refused: Signal<Option<String>>,
    onadd: EventHandler<SenderPattern>,
) -> Element {
    let mut typed = typed;
    let mut refused = refused;
    let add = move || match SenderPattern::parse(&typed.peek()) {
        Ok(sender) => {
            refused.set(None);
            onadd.call(sender);
        }
        // An empty field adds nothing and has nothing wrong with it.
        Err(PatternError::Blank) => {}
        Err(why) => refused.set(Some(copy::errors::sender_refused(&why))),
    };
    let mut on_enter = add;
    rsx! {
        FieldRow { label: copy::fields::SENDER,
            div {
                class: css::vip_add,
                onkeydown: move |event: KeyboardEvent| {
                    // Return that takes an input method's candidate adds nobody.
                    if !event.is_composing() && event.key() == Key::Named(NamedKey::Enter) {
                        event.prevent_default();
                        on_enter();
                    }
                },
                TextField {
                    label: label.to_owned(),
                    value: typed(),
                    placeholder: copy::fields::SENDER_EXAMPLE.to_owned(),
                    validity: mail_ui_kit::common::refusal(refused.read().as_deref()),
                    onkey: move |event: KeyboardEvent| leave_field_for(event, back),
                    oninput: move |value: String| {
                        // Text still being typed is not yet wrong, but a domain anyone has an
                        // address at is whatever comes after it is looked at.
                        refused.set(match SenderPattern::parse(&value) {
                            Err(why @ PatternError::PublicDomain(_)) => {
                                Some(copy::errors::sender_refused(&why))
                            }
                            Ok(_) | Err(PatternError::Blank | PatternError::NotASender(_)) => None,
                        });
                        typed.set(value);
                    },
                }
                Button {
                    label: copy::controls::ADD,
                    common: Common {
                        aria_label: Some(label.to_owned()),
                        ..Common::default()
                    },
                    onclick: on_primary(add),
                }
            }
        }
    }
}

/// A blocked sender as its row names it: with the accounts, when not every one blocks it.
fn shown(entry: &Listed) -> String {
    match &entry.on {
        On::EveryAccount => entry.sender.to_string(),
        On::Accounts(accounts) => format!("{} · {}", entry.sender, accounts.join(", ")),
    }
}

/// Junk Mail › Blocked Senders: a row each with its Remove, and a field that adds one.
#[component]
pub fn BlockedSenders() -> Element {
    // Read again whenever a sender is blocked or let in again, here or elsewhere.
    let mut read = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(
            mail_core::client::Watch::RULES | mail_core::client::Watch::ACCOUNTS,
        );
        let client = mail_ui_kit::live::client();
        async move {
            client
                .blocking()
                .listed()
                .await
                .map_err(mail_ui_kit::remedy::told)
        }
    });
    let mut typed = use_signal(String::new);
    let mut refused = use_signal(|| None::<String>);
    let mut failed = use_signal(|| None::<String>);
    let add = move |sender: SenderPattern| {
        let client = mail_ui_kit::live::client();
        spawn(async move {
            match client.blocking().block(&sender).await {
                Ok(_) => {
                    typed.set(String::new());
                    read.restart();
                }
                Err(why) => refused.set(Some(mail_ui_kit::remedy::told(why))),
            }
        });
    };
    let listed = read.read().clone();
    let (listed, unread) = match listed {
        // None is listed until the first read is in.
        None => (None, None),
        Some(Ok(listed)) => (Some(listed), None),
        Some(Err(why)) => (None, Some(why)),
    };
    let none = listed.as_ref().is_some_and(Vec::is_empty);
    rsx! {
        Form {
            FormSection {
                if none {
                    FieldRow { label: copy::empty::NO_BLOCKED_SENDERS }
                }
                for entry in listed.into_iter().flatten() {
                    FieldRow {
                        key: "{entry.sender}",
                        label: shown(&entry),
                        Button {
                            label: copy::controls::REMOVE,
                            common: Common {
                                aria_label: Some(copy::aria::unblock(&entry.sender.to_string())),
                                ..Common::default()
                            },
                            onclick: {
                                let sender = entry.sender.clone();
                                on_primary(move || {
                                    let client = mail_ui_kit::live::client();
                                    let sender = sender.clone();
                                    spawn(async move {
                                        match client.blocking().unblock(&sender).await {
                                            Ok(_) => read.restart(),
                                            Err(why) => failed.set(Some(mail_ui_kit::remedy::told(why))),
                                        }
                                    });
                                })
                            },
                        }
                    }
                }
                AddSender {
                    label: copy::aria::ADD_BLOCKED_SENDER,
                    back: "[id=\"junk mail-pane-back-detail\"]",
                    typed,
                    refused,
                    onadd: add,
                }
            }
        }
        if let Some(why) = unread {
            Problem { title: copy::titles::BLOCKED_SENDERS, why, onclose: move |()| read.restart() }
        }
        if let Some(why) = failed() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| failed.set(None) }
        }
    }
}
