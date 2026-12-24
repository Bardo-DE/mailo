//! Delete Space...: the question, as an alert.

use super::SpacesHandle;
use dioxus::prelude::*;
use mail_ui_model::copy;
use ui_components::components::content::text_runs::TextLine;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::Alert;
use ui_components::style::space::list::SpaceId;

/// The question, naming the Space, and what is not deleted, drawn as every other question that cannot be
/// undone is: a critical [`Alert`]. Cancel, the safe default, takes the keyboard as it opens, so
/// Return cancels, and Escape presses it. Only Delete deletes. Nothing is offered for the last
/// Space, whose menu has no Delete row. `on_deleted` hears the
/// Space that went.
#[component]
pub(super) fn DeletePart(
    space: SpaceId,
    handle: SpacesHandle,
    on_deleted: EventHandler<SpaceId>,
) -> Element {
    let (count, name) = {
        let signal = handle.spaces();
        let spaces = signal.read();
        (
            spaces.count(),
            spaces.get(space).map_or_default(|one| one.name.clone()),
        )
    };
    if count <= 1 {
        return rsx! {};
    }
    let delete = AlertButton::new(
        copy::controls::DELETE,
        AlertRole::Destructive,
        EventHandler::new(move |()| {
            handle.close_menu();
            if handle.delete(space).is_ok() {
                on_deleted.call(space);
            }
        }),
    );
    let cancel = AlertButton::new(
        copy::controls::CANCEL,
        AlertRole::Cancel,
        EventHandler::new(move |()| handle.close_menu()),
    );
    rsx! {
        Alert {
            title: copy::confirm::delete_space(&name),
            message: Some(TextLine::from(copy::confirm::DELETE_SPACE_KEEPS)),
            style: AlertStyle::Critical,
            buttons: vec![delete, cancel],
        }
    }
}
