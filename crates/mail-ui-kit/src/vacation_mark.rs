//! The sidebar foot's moon: a vacation reply is on for an account of the Space shown. A press
//! opens Settings at that account's Vacation Reply.

use crate::press::on_primary;
use crate::style::css;
use crate::view::{PageId, Shell};
use dioxus::prelude::*;
use mail_core::client::query::Replying;
use mail_ui_model::copy;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::prelude::*;

/// The moon, drawn only while a reply of the Space's accounts is on, named with when the last of
/// them ends if each has an end.
#[component]
pub fn VacationMark(shell: Signal<Shell>) -> Element {
    let on = crate::live::use_live(move || {
        mail_core::client::query::VacationOn(shell.read().shown.space().clone())
    });
    let Some(Replying { account, until }) = on.read().value().and_then(|on| (**on).clone()) else {
        return rsx! {};
    };
    let name = match until {
        Some(end) => copy::aria::vacation_on_until(&crate::menus::when_in_sentence(
            end,
            crate::clock::now(),
            &jiff::tz::TimeZone::system(),
            crate::clock::hours(),
        )),
        None => copy::aria::VACATION_ON.to_owned(),
    };
    rsx! {
        span { class: css::vacation_mark, "data-vacation-on": "true",
            // The foot's right click is the Space's menu; here it is nobody's.
            oncontextmenu: move |event: MouseEvent| {
                event.prevent_default();
                event.stop_propagation();
            },
            Button {
                bezel: Bezel::Toolbar,
                image: ImagePosition::Only,
                label: name.clone(),
                icon: Some(IconSource::Glyph(Icon::Moon)),
                title: Some(name.clone()),
                onclick: on_primary(move || {
                    crate::settings_at::open_account_at(account.clone(), PageId::VACATION)
                }),
            }
        }
    }
}
