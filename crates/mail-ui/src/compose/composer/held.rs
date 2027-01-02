//! A message in the outbox, opened from its row: what it says, and when it leaves.
//!
//! It is read here and not written: the outbox holds it as it was sealed, so an edit could not
//! reach what leaves. That includes one whose send failed and is still queued, to be tried again or
//! after the person signs in. The bar over it says where it stands, and why when it failed, offers
//! Sign In where that is what it waits for, and Cancel Sending while it has not started to leave,
//! which makes it a draft again; the page then opens it in the composer, where it can be changed
//! and sent anew.

use crate::compose::css;
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::compose::addresses::join_addresses;
use mail_domain::{Address, Draft, Retry, SendState};
use mail_logic::fetch::{REASON_AT_MOST, said};
use mail_ui_kit::banner::BannerButton;
use mail_ui_kit::lines::List;
use mail_ui_kit::lines::{Line, list_label};
use mail_ui_kit::menus::when_words;
use mail_ui_kit::need::Need;
use mail_ui_kit::reauth::{SIGN_IN, SignAgain};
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
        // What it waits for, and the server's words below.
        SendState::Failed { retry, .. } => copy::status::send_trouble(retry)
            .unwrap_or(copy::status::WAITING_TO_LEAVE)
            .to_owned(),
        _ => copy::status::WAITING_TO_LEAVE.to_owned(),
    };
    let (why, need) = match &draft.state {
        SendState::Failed { retry, reason } => (
            said(reason, REASON_AT_MOST),
            match retry {
                Retry::NeedsReauth => Some(Need::SignIn),
                Retry::NeedsGrant => Some(Need::Allow),
                Retry::Now | Retry::After(_) | Retry::Fatal | Retry::Unanswered => None,
            },
        ),
        _ => (None, None),
    };
    let failed = matches!(draft.state, SendState::Failed { .. });
    let reauth = try_consume_context::<SignAgain>();
    let accounts = mail_ui_kit::data::use_account_rows();
    let sign_in = need.zip(reauth).and_then(|(need, reauth)| {
        let address = accounts
            .read()
            .iter()
            .find(|row| row.id == draft.account)
            .map(|row| row.address.clone())?;
        Some((reauth, address, need))
    });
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
                    severity: if failed { Severity::Danger } else { Severity::Info },
                    icon: (!failed).then_some(Icon::Clock),
                    common: mail_ui_kit::common::classed(shared::banner_inset),
                    text: says,
                    detail: why.map(TextLine::from),
                    actions: rsx! {
                        if let Some((reauth, address, need)) = sign_in {
                            BannerButton {
                                label: SIGN_IN,
                                common: mail_ui_kit::common::tagged("sign-in", "held"),
                                onpress: move |()| reauth.ask(&address, need),
                            }
                        }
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
                    div { class: css::held_text, "{draft.text_with_original()}" }
                }
            }
        }
    }
}
