//! The sidebar head: the Space's name, quiet, with its menu on a right click only.

use super::{SpacesHandle, css};
use dioxus::prelude::*;
use ui_components::base::geometry::units::{Point, Px};
use ui_components::components::content::label::{Label, LabelRole, LabelStyle};
use ui_components::host::narrow;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;

/// The current Space's name heading the sidebar, as a browser's does. A right click on it opens
/// the Space's menu; a plain press does nothing.
#[component]
pub fn SpaceHead(handle: SpacesHandle) -> Element {
    let (id, name) = {
        let signal = handle.spaces();
        let spaces = signal.read();
        (spaces.current().id, spaces.current().name.clone())
    };
    rsx! {
        div {
            class: css::ds_space_head,
            oncontextmenu: move |event: MouseEvent| {
                event.prevent_default();
                let at = event.client_coordinates();
                handle.open_menu(id, Point { x: Px(narrow::f32_of(at.x)), y: Px(narrow::f32_of(at.y)) });
            },
            Label {
                text: name.clone(),
                style: LabelStyle::Headline,
                role: LabelRole::Secondary,
                common: Common {
                    aria_label: Some(mail_ui_model::copy::aria::the_space(&name)),
                    extra_class: ExtraClass::parse(crate::style::worn::TRUNCATE).ok(),
                    ..Common::default()
                },
            }
        }
    }
}
