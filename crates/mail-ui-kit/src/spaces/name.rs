//! A new Space's name, asked where the menu that made it stood.

use super::{SpacesHandle, css};
use crate::space::SpaceId;
use dioxus::prelude::*;
use mail_ui_model::copy;
use ui_components::base::geometry::placement::{Align, Placement, Side};
use ui_components::base::geometry::units::{Point, Px};
use ui_components::components::fields::text_field::TextField;
use ui_components::components::fields::text_field_focus::FieldFocus;
use ui_components::components::overlays::popover::Popover;
use ui_components::focus::request::use_focus_request;
use ui_components::host::measure::Anchor;
use ui_components::root::common::Common;

/// The new Space's name in a field that takes the keyboard, selected so typing replaces it. The
/// Space is not in the list yet ([`SpacesHandle::begin_new`]): Return with a name adds it, and
/// Escape or a click outside drops it.
#[component]
pub(super) fn NamePart(at: Point, space: SpaceId, handle: SpacesHandle) -> Element {
    let focus = FieldFocus::Controlled(use_focus_request().with_select_all());
    let Some(new) = handle.pending_as(space) else {
        return rsx! {};
    };
    rsx! {
        Popover {
            anchor: Anchor::Point(at),
            placement: Placement::new(Side::Bottom, Align::Start),
            gap: Px(2.0),
            common: Common { aria_label: Some(copy::controls::NEW_SPACE.to_owned()), ..Common::default() },
            onclose: move |()| handle.close_menu(),
            div { class: css::ds_space_name,
                TextField {
                    label: copy::fields::SPACE_NAME,
                    value: new.name,
                    focus,
                    oninput: move |typed: String| handle.rename_pending(typed),
                    onkey: move |event: KeyboardEvent| match event.key() {
                        // A key an input method is composing with is its own.
                        _ if event.is_composing() => {}
                        Key::Named(NamedKey::Enter) => {
                            event.prevent_default();
                            handle.keep_pending();
                        }
                        Key::Named(NamedKey::Escape) => {
                            event.prevent_default();
                            event.stop_propagation();
                            handle.close_menu();
                        }
                        _ => {}
                    },
                }
            }
        }
    }
}
