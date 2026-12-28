//! Push relay: the address of the relay a Microsoft 365 account's new mail is pushed through, a
//! field on the account's Advanced page.
//!
//! Microsoft Graph pushes only to a public HTTPS address, which a desktop has not got; the relay
//! (`relay/` in the repository, deployed by the person on a Cloudflare account of their own) is
//! that address, and passes each notification on (`mail_core::client::testing::core::sync::graph_push`). Empty, the
//! account is checked on a timer as before. The address is kept when the field is left or
//! Return pressed, checked first; why one cannot be a relay's is said under the field, which
//! keeps what was typed until it is changed. Keeping one moves the revision, so the window's
//! scheduler reads again which accounts are pushed to.

use crate::settings::field::leave_field;
use dioxus::prelude::*;
use mail_core::client::RelayRefused;
use mail_core::client::{CallError, Fault};
use mail_ui_kit::data::AccountRow;
use mail_ui_model::copy::errors;
use mail_ui_model::copy::fields::account as row;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;

/// The account's field. Only a Graph account has one (the caller's to know).
#[component]
pub fn PushRelay(row: AccountRow) -> Element {
    let client = mail_ui_kit::live::try_client();
    let id = row.id.clone();
    // The relay as kept, read once the field is up.
    let read = use_resource({
        let (client, id) = (client.clone(), id.clone());
        move || {
            let (client, id) = (client.clone(), id.clone());
            async move {
                match client {
                    // No relay kept is an empty field.
                    Some(client) => client.graph_pushing().relay(id).await.unwrap_or_default(),
                    None => String::new(),
                }
            }
        }
    });
    let mut kept = use_signal(String::new);
    let mut typed = use_signal(String::new);
    use_effect(move || {
        if let Some(read) = read.read().clone() {
            kept.set(read.clone());
            typed.set(read);
        }
    });
    let mut failed = use_signal(|| None::<&'static str>);
    let keep = move || {
        let Some(client) = client.clone() else {
            return;
        };
        let now = typed.peek().trim().to_owned();
        if now == *kept.peek() {
            return;
        }
        let id = id.clone();
        spawn(async move {
            match client.graph_pushing().set_relay(id, &now).await {
                Ok(stored) => {
                    failed.set(None);
                    // No relay stored is an empty field.
                    let stored = stored.unwrap_or_default();
                    kept.set(stored.clone());
                    typed.set(stored);
                }
                Err(error) => failed.set(Some(refused(&error))),
            }
        });
    };
    rsx! {
        FieldRow {
            label: row::PUSH_RELAY,
            help: Some(TextLine::from(row::PUSH_RELAY_HELP)),
            help_on_request: true,
            TextField {
                label: row::PUSH_RELAY,
                value: typed(),
                placeholder: row::PUSH_RELAY_EXAMPLE,
                validity: refusal(failed()),
                onkey: leave_field,
                oninput: move |text: String| {
                    typed.set(text);
                    failed.set(None);
                },
                onblur: {
                    let keep = keep.clone();
                    move |()| keep()
                },
                onsubmit: move |_| keep(),
            }
        }
    }
}

/// Why `error` kept the relay from being set, in the window's words.
fn refused(error: &CallError) -> &'static str {
    match error.fault() {
        Fault::Relay(RelayRefused::NotAnAddress) => errors::RELAY_NOT_AN_ADDRESS,
        Fault::Relay(RelayRefused::NotHttps) => errors::RELAY_NOT_HTTPS,
        Fault::Relay(RelayRefused::Extras) => errors::RELAY_EXTRAS,
        _ => {
            log::warn!("the push relay could not be kept: {error}");
            errors::RELAY_NOT_KEPT
        }
    }
}

/// What the field draws under itself: nothing, or why, with one stamp for each phrasing.
fn refusal(why: Option<&'static str>) -> Validity {
    match why {
        None => Validity::Valid,
        Some(why) => Validity::Invalid(Invalid {
            message: why.into(),
            stamp: EventStamp(u32::try_from(why.len()).unwrap_or(0)),
        }),
    }
}
