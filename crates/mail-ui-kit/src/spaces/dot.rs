//! One Space's dot in the sidebar foot, the switch between Spaces.

use super::css;
use dioxus::prelude::*;
use mail_ui_model::copy;
use ui_components::base::vocab::{Check, Shortcut, selected_word};
use ui_components::components::content::tip_text::TipText;
use ui_components::components::content::title_tip::use_tip;

/// One Space's dot: small and quiet, ink when `on` (the Space on screen), faint ink otherwise.
#[component]
pub(super) fn SpaceDot(
    name: String,
    on: Check,
    shortcut: Shortcut,
    onclick: EventHandler<()>,
) -> Element {
    let tip = use_tip(Some(TipText::new(name.clone()).with_shortcut(shortcut)));
    rsx! {
        button {
            r#type: "button",
            class: css::ds_space_dot,
            "aria-pressed": on.aria(),
            "aria-label": copy::aria::space_named(&name),
            title: tip.native(),
            onmouseover: {
                let tip = tip.clone();
                move |event| tip.over(&event)
            },
            onmouseleave: {
                let tip = tip.clone();
                move |_| tip.out()
            },
            onpointerdown: {
                let tip = tip.clone();
                move |_| tip.press()
            },
            "data-selected": selected_word(on == Check::On),
            onclick: move |_| onclick.call(()),
            onmounted: {
                let tip = tip.clone();
                move |event| tip.mounted(&event)
            },
            span { class: css::ds_space_pip }
        }
        {tip.surface()}
    }
}
