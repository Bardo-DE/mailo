use super::super::css;
use super::edit;
use super::handles::Field;
use super::stops::{GrainRow, Stops};
use dioxus::prelude::*;
use mail_ui_model::copy;
use ui_components::base::geometry::placement::{Align, Placement, Side};
use ui_components::base::geometry::units::Px;
use ui_components::components::overlays::popover::Popover;
use ui_components::components::overlays::tooltip::Tooltip;
use ui_components::host::measure::{Anchor, MountedRef};
use ui_components::root::common::Common;
use ui_components::style::scope::use_scope;
use ui_components::style::space::dot_paint::DotPaint;
use ui_components::style::space::look::SpaceLook;
use ui_components::style::space::palette::derive;
use ui_components::style::space::presets::PRESETS;

/// Whether `event` presses the swatch that has the keyboard: Space or Return, which the renderer
/// does not turn into a click on a bare button.
fn pressed_by(event: &KeyboardEvent) -> bool {
    let presses = matches!(event.key().to_string().as_str(), "Enter" | " ");
    if presses {
        event.prevent_default();
    }
    presses
}

/// The eight presets as round swatches, each painted in its dots' own colours (the picks, not
/// the pale frame), named for itself, in a radio group, then Custom. The swatch whose dots
/// `look` wears is checked; a look that matches no preset checks Custom, which then wears it.
/// A preset's press is `look` with that preset's dots; grain, theme and accent stay, as the
/// editor's presets do.
///
/// Custom opens a popover under it with the colour's field, stops and grain; each drag or nudge
/// there is a whole new look through `onchange`, as fast as the hand moves. `oncommit` hears when
/// the look is settled: after a preset's press, and when the popover closes. A host that writes
/// the look somewhere writes it there, and only follows `onchange`.
#[component]
pub fn PresetSwatches(
    look: SpaceLook,
    onchange: EventHandler<SpaceLook>,
    #[props(default)] oncommit: Option<EventHandler<()>>,
    #[props(default)] common: Common,
) -> Element {
    let scheme = use_scope().scheme;
    let mut shown = use_signal(|| false);
    let mut custom = use_signal(|| None::<MountedRef>);
    // The colour the handles and the arrow keys move.
    let mut picked = use_signal(|| 0usize);
    let commit = move || {
        if let Some(oncommit) = oncommit {
            oncommit.call(());
        }
    };
    let wear = move |look: &SpaceLook, index: usize| {
        onchange.call(edit::preset(look, index));
        commit();
    };
    let paints: Vec<DotPaint> = PRESETS
        .iter()
        .map(|preset| DotPaint::gradient(&derive(preset.dots, scheme).picked))
        .collect();
    let preset = PRESETS.iter().position(|preset| look.dots == preset.dots);
    let own = DotPaint::gradient(&derive(&look.dots, scheme).picked);
    let onpick = move |index: usize| picked.set(index);
    let current = picked().min(look.dots.len().saturating_sub(1));
    let class = common.class(css::ds_preset_swatches);
    let label = common
        .aria_label
        .clone()
        .unwrap_or_else(|| copy::fields::COLOUR.to_owned());
    rsx! {
        div {
            class,
            id: common.id.clone(),
            role: "radiogroup",
            "aria-label": "{label}",
            onmounted: move |event| common.mounted(event),
            for (index, (one, paint)) in PRESETS.iter().zip(&paints).enumerate() {
                Tooltip { key: "{index}", text: one.name,
                button {
                    r#type: "button",
                    class: css::ds_preset,
                    role: "radio",
                    "aria-checked": if preset == Some(index) { "true" } else { "false" },
                    "aria-label": one.name,
                    "data-stops": paint.count(),
                    style: paint.style_attr(),
                    onclick: {
                        let look = look.clone();
                        move |_| wear(&look, index)
                    },
                    onkeydown: {
                        let look = look.clone();
                        move |event: KeyboardEvent| {
                            if pressed_by(&event) {
                                wear(&look, index);
                            }
                        }
                    },
                }
                }
            }
            Tooltip { text: copy::controls::CUSTOM_COLOUR,
            button {
                r#type: "button",
                class: "{css::ds_preset} {css::ds_preset_custom}",
                role: "radio",
                "aria-checked": if preset.is_none() { "true" } else { "false" },
                "aria-haspopup": "dialog",
                "aria-expanded": if shown() { "true" } else { "false" },
                "aria-label": copy::controls::CUSTOM_COLOUR,
                "data-stops": preset.is_none().then(|| own.count()),
                style: preset.is_none().then(|| own.style_attr()),
                onmounted: move |event| custom.set(Some(MountedRef(event.data()))),
                onclick: move |_| shown.set(!shown()),
                onkeydown: move |event| {
                    if pressed_by(&event) {
                        shown.set(!shown());
                    }
                },
            }
            }
        }
        if shown() && let Some(anchor) = custom() {
            Popover {
                anchor: Anchor::Mounted(anchor),
                placement: Placement::new(Side::Bottom, Align::Center),
                gap: Px(4.0),
                arrow: true,
                common: Common { aria_label: Some(copy::controls::CUSTOM_COLOUR.to_owned()), ..Common::default() },
                onclose: move |()| {
                    shown.set(false);
                    commit();
                },
                div {
                    class: css::ds_custom_colour,
                    Field { look: look.clone(), scheme, current, onpick, onchange }
                    Stops { look: look.clone(), scheme, current, onpick, onchange }
                    GrainRow { look, onchange }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PresetSwatches;
    use dioxus::prelude::*;
    use ui_components::assembly::ds::Ds;
    use ui_components::style::appearance::{appearance::Appearance, material::Material};
    use ui_components::style::space::look::SpaceLook;
    use ui_components::style::space::palette::Dot;
    use ui_components::style::space::presets::PRESETS;

    fn page(look: SpaceLook) -> String {
        // The swatches paint in the scope's scheme, which only a `Ds` provides.
        #[component]
        fn Host(look: SpaceLook) -> Element {
            rsx! {
                Ds { appearance: Appearance::default(), material: Material::Window,
                    PresetSwatches { look, onchange: |_| {} }
                }
            }
        }
        let mut dom = VirtualDom::new_with_props(Host, HostProps { look });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn the_preset_the_look_wears_is_the_one_checked() {
        let harbour = SpaceLook {
            dots: PRESETS[2].dots.to_vec(),
            ..SpaceLook::default()
        };
        let html = page(harbour);
        assert_eq!(
            html.matches("role=\"radio\"").count(),
            PRESETS.len() + 1,
            "the presets and Custom: {html}"
        );
        let checked: Vec<&str> = html
            .split("<button")
            .filter(|button| button.contains("aria-checked=\"true\""))
            .collect();
        assert_eq!(checked.len(), 1, "{html}");
        assert!(checked[0].contains("aria-label=\"Harbour\""), "{html}");
        let custom = SpaceLook {
            dots: vec![Dot {
                hue: 10.0,
                chroma: 0.3,
            }],
            ..SpaceLook::default()
        };
        // A look made in the editor, matching no preset, checks Custom, which wears it.
        let html = page(custom);
        let checked: Vec<&str> = html
            .split("<button")
            .filter(|button| button.contains("aria-checked=\"true\""))
            .collect();
        assert_eq!(checked.len(), 1, "{html}");
        assert!(checked[0].contains("aria-label=\"Custom\""), "{html}");
        assert!(checked[0].contains("data-stops=\"1\""), "{html}");
    }
}
