//! The body on its own, for words kept apart from any draft: a signature, a template.

use dioxus::prelude::*;
use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;

use super::attach;
use super::body::Body;
use super::page::{Notice, Page};
use crate::compose::css;
use mail_ui_kit::view::Shell;

/// `page`'s body, where pictures are picked, dropped and pasted as on a draft, and what cannot
/// be taken is said over it.
#[component]
pub fn ApartBody(page: Signal<Page>, shell: Signal<Shell>) -> Element {
    let target = attach::use_drop_target(page);
    let notice = page.read().notice.clone();
    rsx! {
        div {
            "data-drop": target.drop_attr(),
            onmounted: move |event| target.mounted(event),
            ondragover: move |event| attach::take_drag(&target, &event),
            if let Some(notice) = notice {
                InlineBanner {
                    severity: match notice {
                        Notice::Failed(_) => Severity::Danger,
                        Notice::Told(_) => Severity::Info,
                    },
                    text: match notice {
                        Notice::Failed(why) => why,
                        Notice::Told(said) => said,
                    },
                    onclose: move |()| page.write().notice = None,
                    common: mail_ui_kit::common::classed(css::c_notice),
                }
            }
            // A page with no draft under it offers no `/` › Attachment.
            Body { page, shell, on_attach: move |()| {} }
        }
    }
}
