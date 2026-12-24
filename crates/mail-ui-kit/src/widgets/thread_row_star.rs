//! A thread row's star: the button that toggles it. Split
//! from `list_row` so the row's own file holds the row.

use super::thread_row::css;
use dioxus::prelude::*;
use mail_ui_model::copy::{aria, menus};
use ui_components::base::vocab::{Check, Shortcut};
use ui_components::components::content::tip_text::TipText;
use ui_components::components::content::title_tip::use_tip;
use ui_components::focus::click::kept_click;
use ui_components::style::icon::Icon;
use ui_components::style::icon::render::{Glyph, IconSize};
use ui_components::style::icon::style::GlyphStyle;

/// The star's glyph: solid once starred, outline while not.
fn star_glyph(state: Check) -> Element {
    rsx! { Glyph { icon: Icon::Star, size: IconSize::Compact, style: GlyphStyle::of(state) } }
}

/// The star button. Its accessible name is the full wording; its tip is the terse noun, with
/// `shortcut` when the host binds a key.
#[component]
pub(crate) fn StarButton(
    state: Check,
    onchange: EventHandler<Check>,
    #[props(default)] shortcut: Option<Shortcut>,
) -> Element {
    let label = match state {
        Check::On => aria::UNSTAR_THIS,
        Check::Off | Check::Mixed => aria::STAR_THIS,
    };
    let noun = match state {
        Check::On => menus::UNSTAR,
        Check::Off | Check::Mixed => menus::STAR,
    };
    let tip = use_tip(Some(TipText::new(noun).with_shortcut_opt(shortcut)));
    rsx! {
        button {
            r#type: "button",
            class: css::ds_star,
            "aria-pressed": state.aria(),
            "aria-label": label,
            title: tip.native(),
            onpointerdown: {
                let tip = tip.clone();
                move |_| tip.press()
            },
            onmouseover: {
                let tip = tip.clone();
                move |event| tip.over(&event)
            },
            onmouseleave: {
                let tip = tip.clone();
                move |_| tip.out()
            },
            onmounted: {
                let tip = tip.clone();
                move |event| tip.mounted(&event)
            },
            onclick: move |event| {
                // The star acts on its own; the row must not also open.
                event.stop_propagation();
                onchange.call(state.flipped());
                kept_click(&event);
            },
            span { class: css::ds_star_glyph, {star_glyph(state)} }
        }
        {tip.surface()}
    }
}
