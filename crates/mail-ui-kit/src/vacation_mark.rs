//! The sidebar foot's moon: a vacation reply is on for an account of the Space shown, or a server
//! has refused one as it is kept, which the moon then warns of. A press opens Settings at that
//! account's Vacation Reply.

use crate::press::on_primary;
use crate::style::css;
use crate::view::{PageId, Shell};
use dioxus::prelude::*;
use mail_core::client::query::{ReplyKept, Replying};
use mail_ui_model::copy;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::prelude::*;
use ui_components::style::icon::render::Glyph;

/// The moon, drawn only while a reply of the Space's accounts is on or refused by its server,
/// named with when the last of them ends if each has an end, or with what the server has not
/// taken and why.
#[component]
pub fn VacationMark(shell: Signal<Shell>) -> Element {
    let on = crate::live::use_live(move || {
        mail_core::client::query::VacationOn(shell.read().shown.space().clone())
    });
    let Some(Replying {
        account,
        until,
        unsent,
    }) = on.read().value().and_then(|on| (**on).clone())
    else {
        return rsx! {};
    };
    let warns = unsent.is_some();
    let stands = match until {
        Some(end) => copy::aria::vacation_on_until(&crate::menus::when_in_sentence(
            end,
            crate::clock::now(),
            &jiff::tz::TimeZone::system(),
            crate::clock::hours(),
        )),
        None => copy::aria::VACATION_ON.to_owned(),
    };
    let name = unsent.map_or(stands, |unsent| {
        let line = match unsent.kept {
            ReplyKept::On => copy::status::replying::ON_NOT_SENT,
            ReplyKept::Off => copy::status::replying::OFF_NOT_SENT,
        };
        copy::status::because(line, &copy::status::server_refused(&unsent.why))
    });
    let class = match warns {
        true => format!("{} {}", css::vacation_mark, css::needs_you),
        false => css::vacation_mark.to_owned(),
    };
    rsx! {
        span { class, "data-vacation-on": "true", "data-reply-unsent": warns.then_some("true"),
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

/// The warning triangle beside a switch whose reply the server has not taken, `why` its tip.
#[component]
pub fn NotTakenMark(why: String) -> Element {
    rsx! {
        Tooltip { text: why.clone(),
            span { class: format!("{} {}", css::draft_mark, css::needs_you), role: "img", aria_label: why.clone(), "data-not-taken": "true",
                Glyph { icon: Icon::TriangleAlert, size: IconSize::Compact }
            }
        }
    }
}
