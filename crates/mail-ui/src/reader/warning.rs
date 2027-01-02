//! The warning at the head of a message: its sender imitates someone, a link of it names another
//! site, its sender's checks failed, or the person reported it. One banner, the worst finding
//! first, with the rest a press away. What is wrong is judged in
//! [`mail_logic::trust::warnings`]; this draws it.

use crate::reader::checks::use_checks;
use crate::reader::css;
use dioxus::prelude::*;
use mail_core::client::auth::standing;
use mail_domain::Message;
use mail_logic::reader::FrameBody;
use mail_logic::trust::links_of;
use mail_logic::trust::warnings::{Finding, Known, Sent, Vouched, findings};
use mail_ui_kit::banner::BannerButton;
use mail_ui_model::copy;
use mail_ui_model::settings::MailSettings;
use std::sync::Arc;
use ui_components::prelude::*;

/// The warning over `message`, if there is anything to warn about. `known` is `None` until the
/// person's correspondents are read, and nothing is judged before then; `reported` says the
/// person reported this message, which is then all the banner says, with Not Phishing to take
/// that back (`on_withdraw`).
#[component]
pub fn Warning(
    message: Message,
    body: Option<Arc<FrameBody>>,
    known: Option<Arc<Known>>,
    reported: bool,
    on_withdraw: EventHandler<()>,
) -> Element {
    let checks = use_checks(message.id, message.body.raw());
    let settings = use_hook(try_consume_context::<Signal<MailSettings>>);
    let mut all = use_signal(|| false);
    let (fine, trusted) = settings
        .map(|settings| {
            let reading = &settings.read().reading;
            (
                reading.senders_not_warned.clone(),
                reading.trusted_image_senders.clone(),
            )
        })
        .unwrap_or_default(); // a reader with no window around it has been told of no sender
    let found = use_memo(use_reactive!(|message, body, known, fine, trusted| {
        let checked = checks();
        let Some(known) = known else {
            return Vec::new();
        };
        // Judged once the checks are in: a finding drawn and then withdrawn is worse than one
        // a moment late. A message with no body here has none to wait for.
        if checked.is_none() && message.body.raw().is_some() {
            return Vec::new();
        }
        let links = body
            .as_deref()
            .and_then(FrameBody::frame_html)
            .map(links_of)
            .unwrap_or_default();
        let addressed: Vec<_> = message.to.iter().chain(&message.cc).cloned().collect();
        let sent = Sent {
            from: message.from.as_ref(),
            reply_to: &message.reply_to,
            addressed: &addressed,
            standing: checked.flatten().as_ref().map(standing),
            links: &links,
        };
        let vouched = Vouched {
            fine: &fine,
            trusted: &trusted,
        };
        findings(&sent, &known, &vouched)
    }));
    if reported {
        return rsx! {
            div { class: css::trust_warn,
                InlineBanner {
                    severity: Severity::Warn,
                    icon: Some(Icon::TriangleAlert),
                    text: copy::warnings::REPORTED,
                    detail: Some(TextLine::from(copy::warnings::REPORTED_DETAIL)),
                    actions: Some(rsx! {
                        BannerButton {
                            label: copy::menus::NOT_PHISHING.to_owned(),
                            onpress: move |()| on_withdraw.call(()),
                        }
                    }),
                }
            }
        };
    }
    let found = found();
    let Some((worst, rest)) = found.split_first() else {
        return rsx! {};
    };
    let (text, detail) = copy::warnings::said(worst);
    // Calling a sender fine does not silence a failed check, so it is not offered beside one.
    let excusable = message
        .from
        .as_ref()
        .filter(|_| {
            !found
                .iter()
                .any(|finding| matches!(finding, Finding::FailedChecks { .. }))
        })
        .map(|from| from.email.key());
    let count = rest.len();
    rsx! {
        div { class: css::trust_warn,
            InlineBanner {
                severity: Severity::Warn,
                icon: Some(Icon::TriangleAlert),
                text,
                detail: Some(TextLine::from(detail)),
                actions: (count > 0 || excusable.is_some()).then(|| rsx! {
                    if count > 0 {
                        BannerButton {
                            label: if all() { copy::warnings::SHOW_FEWER.to_owned() } else { copy::warnings::show_more(count) },
                            onpress: move |()| all.toggle(),
                        }
                    }
                    if let Some(address) = excusable.clone() {
                        BannerButton {
                            label: copy::warnings::SENDER_IS_FINE.to_owned(),
                            onpress: move |()| {
                                let address = address.clone();
                                mail_ui_kit::prefs::remember(|settings| {
                                    settings.reading.stop_warning_about(&address);
                                });
                            },
                        }
                    }
                }),
            }
            if all() {
                for finding in rest.iter() {
                    Also { finding: finding.clone() }
                }
            }
        }
    }
}

/// A finding under the worst one, a banner as that is.
#[component]
fn Also(finding: Finding) -> Element {
    let (text, detail) = copy::warnings::said(&finding);
    rsx! {
        InlineBanner {
            severity: Severity::Warn,
            icon: Some(Icon::TriangleAlert),
            text,
            detail: Some(TextLine::from(detail)),
        }
    }
}
