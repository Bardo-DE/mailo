//! A message in the outbox, opened from its row: what it says, and when it leaves.
//!
//! It is read here and not written: the outbox holds it as it was sealed, so an edit could not
//! reach what leaves. That includes one whose send failed and is still queued, to be tried again or
//! after the person signs in. The bar over it says where it stands and offers Cancel Sending while it has
//! not started to leave, which makes it a draft again; the page then opens it in the composer,
//! where it can be changed and sent anew.

use crate::compose::css;
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::compose::addresses::join_addresses;
use mail_domain::{Address, Draft, SendState};
use mail_ui_kit::banner::BannerButton;
use mail_ui_kit::lines::List;
use mail_ui_kit::lines::{Line, list_label};
use mail_ui_kit::menus::when_words;
use mail_ui_kit::style as shared;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;
use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;

/// `draft`, which is in the outbox or on its way.
#[component]
pub(super) fn HeldPage(draft: Draft, shell: Signal<Shell>) -> Element {
    let id = draft.id;
    let subject = mail_domain::subject_or_none(&draft.subject).into_owned();
    let says = match &draft.state {
        SendState::Scheduled { at } => copy::status::leaves(&when_words(
            *at,
            Timestamp::now(),
            &jiff::tz::TimeZone::system(),
            mail_ui_kit::clock::hours(),
        )),
        SendState::Sending => copy::status::BEING_SENT.to_owned(),
        // Why it has not gone, as the pill says it.
        SendState::Failed { retry, reason } => super::pill::not_sent(retry, reason).map_or_else(
            || copy::status::WAITING_TO_LEAVE.to_owned(),
            |(said, _)| said,
        ),
        _ => copy::status::WAITING_TO_LEAVE.to_owned(),
    };
    let cancellable = draft.state != SendState::Sending;
    let lines = [
        (List::To, &draft.to),
        (List::Cc, &draft.cc),
        (List::Bcc, &draft.bcc),
    ]
    .into_iter()
    .filter(|(_, who)| !who.is_empty())
    .map(|(list, who): (List, &Vec<Address>)| (list, join_addresses(who)))
    .collect::<Vec<_>>();
    rsx! {
        div { class: css::cpage, "data-held": "{subject}",
            div { class: css::c_scroll,
                InlineBanner {
                    severity: Severity::Info,
                    icon: Some(Icon::Clock),
                    common: mail_ui_kit::common::classed(shared::banner_inset),
                    text: says,
                    actions: rsx! {
                        if cancellable {
                            BannerButton {
                                label: copy::menus::CANCEL_SENDING,
                                // A refusal is said in the toast; the message stays as it was.
                                onpress: move |()| {
                                    spawn(async move {
                                        #[expect(
                                            clippy::let_underscore_must_use,
                                            reason = "`cancel_scheduled` says a refusal in the toast itself"
                                        )]
                                        let _ = super::cancel_scheduled(shell, id).await;
                                    });
                                },
                            }
                        }
                    },
                }
                div { class: css::c_head,
                    h1 { class: css::c_title, "{subject}" }
                }
                div { class: css::c_props,
                    for (list, who) in lines {
                        Line { key: "{list_label(list)}", label: list_label(list), row: list_label(list),
                            span { "{who}" }
                        }
                    }
                }
                div { class: css::c_main,
                    div { class: css::held_text, "{draft.text}" }
                }
            }
        }
    }
}
