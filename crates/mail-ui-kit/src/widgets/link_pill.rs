//! `LinkPill`: the link under the pointer, as a rounded pill.
//!
//! It shows the real destination's registered domain; when the pointer rests on it (`HoverIntent`,
//! the `Label` profile) it expands to the whole address, and a click hands the address to the
//! caller to copy and says "Copied" for the toast's hold. The honest or lying decision is mailo's:
//! a lying link turns the pill loud. The consumer mounts it in the reader the moment the pointer is
//! over a link; it fades in over `--t-quick` like every floating surface.

stylance::import_style!(css, "link_pill.css");

use crate::widgets::hold_for::{Begin, HoldFor, HoldForIn, use_hold_for};
use dioxus::prelude::*;
use mail_ui_model::copy::{controls, errors, tooltips};
use ui_components::components::app::hover_open::use_hover_open;
use ui_components::motion::anim::Anim;
use ui_components::motion::entrance::use_entrance;
use ui_components::motion::hover_intent::HoverProfile;
use ui_components::root::common::Common;
use ui_components::style::icon::Icon;
use ui_components::style::icon::render::{Glyph, IconSize};
use ui_components::style::tokens::delay::DelayToken;

/// Where a link goes, as mail decided it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LinkTarget {
    /// The text and the href agree.
    Honest {
        /// Scheme and subdomain, dimmed: `https://www.`.
        scheme_sub: String,
        /// The registered domain, bold.
        registered: String,
        /// The path, dimmed.
        path: String,
    },
    /// The text names another registered domain.
    Lying {
        /// Where it really goes.
        registered: String,
        /// What the text claimed.
        shown: String,
    },
}

/// The link's destination. `href` is what a press hands to `oncopy`.
#[component]
pub fn LinkPill(
    target: LinkTarget,
    href: String,
    oncopy: EventHandler<String>,
    #[props(default)] common: Common,
) -> Element {
    let presence = use_entrance(Anim::PaletteFade).slug();
    let hover = use_hover_open(HoverProfile::Label);
    // The pill shrinks to "Copied" and the pointer is no longer over it, so the word cannot
    // wait for a leave: it stays for the toast's hold.
    let copied = use_hold_for(DelayToken::ToastHold.delay(), Begin::OnStart);
    let expanded = hover.shown();
    let (truth, words) = match (&target, *copied.state().read()) {
        (_, HoldFor::Held(_)) => (
            truth(&target),
            rsx! {
                span { {controls::COPIED} }
            },
        ),
        (
            LinkTarget::Honest {
                scheme_sub,
                registered,
                path,
            },
            HoldFor::Rest | HoldFor::Done,
        ) => (
            "honest",
            rsx! {
                if expanded {
                    span { class: css::ds_link_pill_dim, "{scheme_sub}" }
                }
                b { "{registered}" }
                if expanded {
                    span { class: css::ds_link_pill_dim, "data-part": "path", "{path}" }
                }
            },
        ),
        (LinkTarget::Lying { registered, shown }, HoldFor::Rest | HoldFor::Done) => (
            "lying",
            rsx! {
                Glyph { icon: Icon::X, size: IconSize::Small }
                span {
                    {errors::GOES_TO}
                    b { "{registered}" }
                    if expanded {
                        {errors::not_the_shown(shown)}
                    }
                }
            },
        ),
    };
    let class = common.class(css::ds_link_pill);
    let data = common.data_attributes();
    rsx! {
        div {
            id: common.id.clone(),
            class,
            role: "status",
            "data-truth": truth,
            "data-presence": presence,
            "data-expanded": expanded.then_some("true"),
            "aria-label": common.aria_label.clone(),
            title: tooltips::COPY_LINK,
            onmounted: move |event| common.mounted(event),
            onpointerenter: move |_| hover.over(),
            onpointerleave: move |_| hover.out(),
            onclick: {
                let href = href.clone();
                move |_| {
                    copied.send(HoldForIn::Start);
                    oncopy.call(href.clone());
                }
            },
            ..data,
            {words}
        }
    }
}

/// The `data-truth` word of `target`.
fn truth(target: &LinkTarget) -> &'static str {
    match target {
        LinkTarget::Honest { .. } => "honest",
        LinkTarget::Lying { .. } => "lying",
    }
}

#[cfg(test)]
mod tests {
    use super::{LinkTarget, truth};

    const CSS: &str = include_str!("link_pill.css");

    #[test]
    fn a_target_is_honest_or_lying() {
        let honest = LinkTarget::Honest {
            scheme_sub: "https://www.".to_string(),
            registered: "acme.example".to_string(),
            path: "/a".to_string(),
        };
        let lying = LinkTarget::Lying {
            registered: "g00gle.xyz".to_string(),
            shown: "google.com".to_string(),
        };
        assert_eq!(truth(&honest), "honest");
        assert_eq!(truth(&lying), "lying");
    }

    #[test]
    fn the_pill_fades_in_and_answers_the_pointer() {
        for rule in [
            "animation:fade var(--t-quick) var(--e-out);",
            "cursor:pointer;",
            "pointer-events:auto;",
        ] {
            assert!(CSS.contains(rule), "link_pill.css lacks {rule}");
        }
    }

    #[test]
    fn the_pill_is_ink_on_paper_and_danger_when_it_lies() {
        for rule in [
            ".ds-link-pill{",
            "background:var(--ink); color:var(--paper);",
            ".ds-link-pill b{ color:var(--paper);",
            ".ds-link-pill[*|data-truth=lying]{ background:var(--danger); color:var(--danger-ink); }",
        ] {
            assert!(CSS.contains(rule), "link_pill.css lacks {rule}");
        }
    }
}
