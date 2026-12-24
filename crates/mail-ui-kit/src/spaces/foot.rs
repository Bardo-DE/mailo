//! The sidebar foot: [leading slot] [the Space dots] [trailing slot].

use super::chord::space_shortcut;
use super::dot::SpaceDot;
use super::{SpacesHandle, css};
use dioxus::prelude::*;
use ui_components::base::geometry::units::{Point, Px};
use ui_components::base::vocab::Check;
use ui_components::host::narrow;

/// The foot of a sidebar that has Spaces.
///
/// `leading` and `trailing` are the sidebar's own. The dots take the free width between; with one
/// Space there is nothing to switch to, so no dot and no dots group is drawn, and an empty gap
/// keeps that width. Each Space is a small dot: the current one larger and in ink, the others
/// faint ink. A right click on a dot is that Space's menu; a click switches, unless a part of a
/// Space's menu is open.
#[component]
pub fn SpacesFoot(handle: SpacesHandle, leading: Element, trailing: Element) -> Element {
    let current = handle.current();
    let dots: Vec<_> = handle
        .spaces()
        .read()
        .list()
        .iter()
        .enumerate()
        .map(|(index, space)| (index, space.id, space.name.clone()))
        .collect();
    rsx! {
        div { class: css::ds_spaces_foot,
            {leading}
            if dots.len() < 2 {
                div { class: css::ds_spaces_gap }
            } else {
                div { class: css::ds_spaces_dots, role: "group", "aria-label": mail_ui_model::copy::titles::SPACES,
                    for (index, id, name) in dots {
                        span {
                            key: "{id.0}",
                            class: css::ds_spaces_dot_hold,
                            "data-current": if id == current { "true" } else { "false" },
                            oncontextmenu: move |event: MouseEvent| {
                                event.prevent_default();
                                event.stop_propagation();
                                let at = event.client_coordinates();
                                handle.open_menu(id, Point { x: Px(narrow::f32_of(at.x)), y: Px(narrow::f32_of(at.y)) });
                            },
                            SpaceDot {
                                name,
                                on: if id == current { Check::On } else { Check::Off },
                                shortcut: space_shortcut(index),
                                onclick: move |()| {
                                    drop(handle.switch(id)); // Applied inside; what it returns is for a caller that follows it.
                                },
                            }
                        }
                    }
                }
            }
            {trailing}
        }
    }
}
