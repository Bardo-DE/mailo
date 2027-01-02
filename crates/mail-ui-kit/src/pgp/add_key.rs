//! The sheets that add someone's OpenPGP key without a file: pasted as text, or looked up by
//! address. A key a lookup finds is shown with its fingerprint, and kept only by Add Key.

use crate::style::css;
use jiff::Timestamp;
use mail_domain::PgpKey;
use ui_components::components::content::label::LabelRole;
use ui_components::components::controls::button_model::Answers;
use ui_components::components::fields::text_field_model::{FieldKind, FieldRows};
use ui_components::components::overlays::sheet_width::SheetWidth;
use ui_components::prelude::*;

use dioxus::prelude::*;

use super::key_row::lifetime;
use super::keys::Job;
use super::{Busy, grouped, who};
use crate::common::in_card;
use crate::press::{available, on_primary};
use mail_ui_model::copy;

/// Which of the sheets is up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adding {
    Nothing,
    Paste,
    LookUp,
    /// What a lookup found, not kept yet.
    Found(Box<PgpKey>),
}

/// The sheet for `adding`, if any.
#[component]
pub fn AddKey(adding: Signal<Adding>, run: Callback<Job>, busy: Busy) -> Element {
    let mut adding = adding;
    let mut typed = use_signal(String::new);
    let working = busy == Busy::Working;
    let mut close = move || {
        typed.set(String::new());
        adding.set(Adding::Nothing);
    };
    let cancel = rsx! {
        Button {
            label: copy::controls::CANCEL,
            answers: Answers::Escape,
            onclick: on_primary(close),
        }
    };
    // Runs what was typed as the job `of` makes of it, and puts the sheet away.
    let mut send = move |of: fn(String) -> Job| {
        let text = typed.peek().trim().to_owned();
        if text.is_empty() {
            return;
        }
        close();
        run.call(of(text));
    };
    let nothing_typed = typed.read().trim().is_empty();
    match adding() {
        Adding::Nothing => rsx! {},
        Adding::Paste => rsx! {
            Sheet {
                label: copy::titles::PASTE_A_KEY.to_owned(),
                width: SheetWidth::Narrow,
                common: in_card(),
                onclose: move |()| close(),
                div { class: css::sheet_form,
                    TextField {
                        label: copy::titles::PASTE_A_KEY.to_owned(),
                        value: typed(),
                        kind: FieldKind::Multiline,
                        rows: FieldRows::Six,
                        oninput: move |value: String| typed.set(value),
                    }
                    div { class: css::sheet_actions,
                        {cancel}
                        Button {
                            label: copy::controls::ADD_KEY,
                            availability: available(!working && !nothing_typed),
                            onclick: on_primary(move || send(Job::Paste)),
                        }
                    }
                }
            }
        },
        Adding::LookUp => rsx! {
            Sheet {
                label: copy::titles::LOOK_UP_A_KEY.to_owned(),
                width: SheetWidth::Narrow,
                common: in_card(),
                onclose: move |()| close(),
                div { class: css::sheet_form,
                    TextField {
                        label: copy::titles::LOOK_UP_A_KEY.to_owned(),
                        value: typed(),
                        help: Some(TextLine::from(copy::help::ASKS_THEIR_DOMAIN)),
                        oninput: move |value: String| typed.set(value),
                        onsubmit: move |_| send(Job::Find),
                    }
                    div { class: css::sheet_actions,
                        {cancel}
                        Button {
                            label: copy::controls::LOOK_UP,
                            availability: available(!working && !nothing_typed),
                            onclick: on_primary(move || send(Job::Find)),
                        }
                    }
                }
            }
        },
        Adding::Found(found) => {
            let fingerprint = grouped(&found.fingerprint.to_string());
            let dates = lifetime(&found, Timestamp::now()).join(" · ");
            let name = who(&found);
            rsx! {
                Sheet {
                    label: name.clone(),
                    width: SheetWidth::Narrow,
                    common: in_card(),
                    onclose: move |()| close(),
                    div { class: css::sheet_form,
                        Label { text: name }
                        Label { text: copy::help::found_key(&fingerprint), role: LabelRole::Secondary }
                        Label { text: dates, role: LabelRole::Secondary }
                        div { class: css::sheet_actions,
                            {cancel}
                            Button {
                                label: copy::controls::ADD_KEY,
                                availability: available(!working),
                                onclick: on_primary(move || {
                                    close();
                                    run.call(Job::Keep(found.clone()));
                                }),
                            }
                        }
                    }
                }
            }
        }
    }
}
