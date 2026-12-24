//! A message held to leave at a time, opened from its row: what it says, and when it leaves.
//!
//! It is read here and not written: the outbox holds it as it was sealed, so an edit could not
//! reach what leaves. The bar over it names the time and offers Cancel Sending, which makes it a
//! draft again; the page then opens it in the composer, where it can be changed and sent anew.

use crate::compose::css;
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::compose::addresses::join_addresses;
use mail_domain::{Address, Draft};
use mail_ui_kit::lines::List;
use mail_ui_kit::lines::{Line, list_label};
use mail_ui_kit::menus::when_words;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;
use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// `draft`, held to leave `at`.
#[component]
pub(super) fn HeldPage(
    draft: Draft,
    at: Timestamp,
    shell: Signal<Shell>,
    /// Cancel Sending went through: the message is a draft again, to be written.
    on_cancelled: EventHandler<()>,
) -> Element {
    let id = draft.id;
    let subject = mail_domain::subject_or_none(&draft.subject).into_owned();
    let leaves = copy::status::leaves(&when_words(
        at,
        Timestamp::now(),
        &jiff::tz::TimeZone::system(),
        mail_ui_kit::clock::hours(),
    ));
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
                    text: leaves,
                    actions: rsx! {
                        Button {
                            label: copy::menus::CANCEL_SENDING,
                            common: Common {
                                aria_label: Some(copy::menus::CANCEL_SENDING.to_owned()),
                                ..Common::default()
                            },
                            // A refusal is said in the toast; the message stays as it was.
                            onclick: on_primary(move || {
                                spawn(async move {
                                    if super::cancel_scheduled(shell, id).await.is_ok() {
                                        on_cancelled.call(());
                                    }
                                });
                            }),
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
