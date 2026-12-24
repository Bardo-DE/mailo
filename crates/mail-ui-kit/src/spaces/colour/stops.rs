//! The rows under the colour field: the stops, one per colour, and the grain.

use super::super::css;
use super::edit;
use dioxus::prelude::*;
use mail_ui_model::copy;
use ui_components::base::vocab::Check;
use ui_components::components::controls::button::Button;
use ui_components::components::controls::chip::{Chip, ChipVariant};
use ui_components::components::controls::chip_dot::ChipDot;
use ui_components::components::controls::slider::Slider;
use ui_components::components::lists::section_header::SectionHeader;
use ui_components::ids::Fraction;
use ui_components::style::appearance::theme::Scheme;
use ui_components::style::icon::Icon;
use ui_components::style::space::{
    look::{Grain, SpaceLook},
    palette::derive,
};
use ui_components::style::tokens::control_size::ControlSize;

/// The stop chips under the field and the "+ Colour" button.
#[component]
pub(super) fn Stops(
    look: SpaceLook,
    scheme: Scheme,
    current: usize,
    onpick: EventHandler<usize>,
    onchange: EventHandler<SpaceLook>,
) -> Element {
    let palette = derive(&look.dots, scheme);
    let removable = look.dots.len() > 1;
    let room = look.dots.len() < edit::MAX_DOTS;
    let look_add = look.clone();
    rsx! {
        div { class: css::ds_stops,
            for (index, dot) in look.dots.iter().copied().enumerate() {
                Chip {
                    key: "{index}",
                    variant: ChipVariant::Neutral,
                    text: format!("{}°", dot.hue.round()),
                    dot: palette.picked.get(index).cloned().map(ChipDot::Colour),
                    pressed: if index == current { Check::On } else { Check::Off },
                    onpress: move |_| onpick.call(index),
                    onremove: removable.then(|| {
                        let look = look.clone();
                        EventHandler::new(move |()| {
                            onpick.call(0);
                            onchange.call(edit::removed(&look, index));
                        })
                    }),
                }
            }
            if room {
                Button {
                    size: ControlSize::Mini,
                    label: copy::controls::ADD_COLOUR,
                    icon: Icon::Plus,
                    onclick: move |_| {
                        let next = edit::added(&look_add);
                        onpick.call(next.dots.len() - 1);
                        onchange.call(next);
                    },
                }
            }
        }
    }
}

/// The grain row: a header with the value, over a slider (0 to 100, as thousandths).
#[component]
pub(super) fn GrainRow(look: SpaceLook, onchange: EventHandler<SpaceLook>) -> Element {
    let grain = look.grain.0.min(100);
    rsx! {
        div {
            SectionHeader { title: copy::headers::GRAIN, value: grain.to_string() }
            Slider {
                label: copy::headers::GRAIN,
                value: Fraction(u16::from(grain) * 10),
                step: Fraction(10),
                onchange: move |fraction: Fraction| {
                    let grain = Grain(edit::grain_of(fraction));
                    onchange.call(SpaceLook { grain, ..look.clone() });
                },
            }
        }
    }
}
