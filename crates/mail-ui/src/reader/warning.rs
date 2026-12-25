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
use mail_logic::trust::warnings::{Finding, Known, Sent, findings};
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use mail_ui_model::settings::MailSettings;
use std::sync::Arc;
use ui_components::components::content::label::{LabelRole, LabelStyle};
use ui_components::components::controls::button_model::Bezel;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// The warning over `message`, if there is anything to warn about. `known` is `None` until the
/// person's correspondents are read, and nothing is judged before then; `reported` says the
/// person reported this message, which is then all the banner says.
#[component]
pub fn Warning(
    message: Message,
    body: Option<Arc<FrameBody>>,
    known: Option<Arc<Known>>,
    reported: bool,
) -> Element {
    let checks = use_checks(message.id, message.body.raw());
    let settings = use_hook(try_consume_context::<Signal<MailSettings>>);
    let mut all = use_signal(|| false);
    let fine = settings
        .map(|settings| settings.read().reading.senders_not_warned.clone())
        .unwrap_or_default();
    let found = use_memo(use_reactive!(|message, body, known, fine| {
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
        findings(&sent, &known, &fine)
    }));
    if reported {
        return rsx! {
            div { class: css::trust_warn,
                InlineBanner {
                    severity: Severity::Warn,
                    icon: Some(Icon::TriangleAlert),
                    text: copy::warnings::REPORTED,
                    detail: Some(TextLine::from(copy::warnings::REPORTED_DETAIL)),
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
                        Press {
                            label: if all() { copy::warnings::SHOW_FEWER.to_owned() } else { copy::warnings::show_more(count) },
                            onpress: move |()| all.toggle(),
                        }
                    }
                    if let Some(address) = excusable.clone() {
                        Press {
                            label: copy::warnings::SENDER_IS_FINE.to_owned(),
                            onpress: move |()| {
                                let address = address.clone();
                                if let Err(why) = mail_ui_kit::prefs::change(|settings| {
                                    settings.reading.stop_warning_about(&address);
                                }) {
                                    log::warn!("sender warnings: {why}");
                                }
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

/// One of the banner's buttons.
#[component]
fn Press(label: String, onpress: EventHandler<()>) -> Element {
    rsx! {
        Button {
            bezel: Bezel::Inline,
            label: label.clone(),
            common: Common { aria_label: Some(label), ..Common::default() },
            onclick: on_primary(move || onpress.call(())),
        }
    }
}

/// A finding under the worst one.
#[component]
fn Also(finding: Finding) -> Element {
    let (text, detail) = copy::warnings::said(&finding);
    rsx! {
        p {
            Label { text, style: LabelStyle::Footnote }
            Label { text: detail, role: LabelRole::Secondary, style: LabelStyle::Footnote }
        }
    }
}
