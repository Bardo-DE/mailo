//! The Space's menu: what it lists, what a pick does, and the part each row opens.

use super::SpacesHandle;
use super::delete::DeletePart;
use super::name::NamePart;
use super::open_menu::{OpenMenu, Showing};
use crate::space::{Mail, SpaceId};
use dioxus::prelude::*;
use mail_ui_model::copy;
use ui_components::base::vocab::{Availability, Check};
use ui_components::components::menus::item::item::MenuItem;
use ui_components::host::measure::Anchor;
use ui_components::prelude::{Menu, MenuPlacement};
use ui_components::root::common::Common;
use ui_components::style::appearance::theme::Theme;
use ui_components::style::space::look::SpaceLook;
use ui_components::words::Word;

/// A row of the Space's menu, or a row its window added.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum SpacePick<A> {
    /// Edit Space…: its page.
    Edit,
    /// Appearance, one of the themes.
    Theme(Theme),
    /// New Space, which asks its name at once.
    New,
    /// Delete Space…: a critical alert that asks first.
    Delete,
    /// A pick from the window's own rows.
    Extra(A),
}

/// The menu for a Space looking like `look`, one of `count`: Edit Space, Appearance, the window's
/// `extra` rows, a rule, New Space, and Delete only while there is another Space to show.
pub(super) fn rows<A: Clone>(
    look: &SpaceLook,
    count: usize,
    extra: Vec<MenuItem<A>>,
) -> Vec<MenuItem<SpacePick<A>>> {
    let themes = Theme::ALL
        .iter()
        .map(|theme| {
            let check = if look.theme == *theme {
                Check::On
            } else {
                Check::Off
            };
            MenuItem::new(SpacePick::Theme(*theme), theme.label()).with_check(check)
        })
        .collect();
    let mut out = vec![
        MenuItem::new(SpacePick::Edit, copy::menus::EDIT_SPACE),
        MenuItem::Submenu {
            title: copy::menus::SPACE_APPEARANCE.to_owned(),
            image: None,
            availability: Availability::Enabled,
            children: themes,
        },
    ];
    out.extend(extra.into_iter().map(|item| item.map(&SpacePick::Extra)));
    out.push(MenuItem::Separator);
    out.push(MenuItem::new(SpacePick::New, copy::controls::NEW_SPACE_ROW));
    if count > 1 {
        out.push(MenuItem::new(
            SpacePick::Delete,
            copy::controls::DELETE_SPACE,
        ));
    }
    out
}

/// The menu of whichever Space the handle has open; nothing while none is.
///
/// Rows, in order: Edit Space…, Appearance, the window's `extra` (whose picks reach `on_extra`;
/// give them `keep_open` to keep the menu up), a rule, New Space, and Delete Space… while there is
/// more than one. Edit Space… closes the menu and calls `on_edit` with the Space's id. New Space
/// asks its name in a field at the pointer. Delete asks in a critical alert, as any question that
/// cannot be undone does; `on_deleted` hears a deleted Space's id. Each part takes the keyboard
/// as it opens and hands it back on close.
#[component]
pub fn SpaceMenu<A>(
    handle: SpacesHandle,
    new_payload: Callback<(), Mail>,
    extra: Vec<MenuItem<A>>,
    on_extra: EventHandler<(SpaceId, A)>,
    on_edit: EventHandler<SpaceId>,
    on_deleted: EventHandler<SpaceId>,
) -> Element
where
    A: Clone + PartialEq + 'static,
{
    let Some(OpenMenu {
        space: id,
        at,
        showing,
    }) = handle.open()
    else {
        return rsx! {};
    };
    match showing {
        // A new Space is named before it is in the list.
        Showing::Name => rsx! { NamePart { at, space: id, handle } },
        Showing::Delete => rsx! { DeletePart { space: id, handle, on_deleted } },
        Showing::Menu => {
            let held = handle.spaces();
            let spaces = held.read();
            let Some(space) = spaces.get(id) else {
                return rsx! {};
            };
            rsx! {
                Menu::<SpacePick<A>> {
                    placement: MenuPlacement::Context,
                    anchor: Anchor::Point(at),
                    items: rows(&space.look, spaces.count(), extra),
                    common: Common {
                        aria_label: Some(copy::aria::space_named(&space.name)),
                        ..Common::default()
                    },
                    onpick: move |pick: SpacePick<A>| match pick {
                        SpacePick::Theme(theme) => handle.apply(id, |one| one.look.theme = theme),
                        SpacePick::Edit => {
                            handle.close_menu();
                            on_edit.call(id);
                        }
                        SpacePick::Delete => handle.show(id, at, Showing::Delete),
                        SpacePick::New => handle.begin_new(new_payload.call(()), at),
                        SpacePick::Extra(pick) => on_extra.call((id, pick)),
                    },
                    // A pick that opened a part has already put the part in the menu's place:
                    // only the menu itself closes here.
                    onclose: move |()| {
                        if handle.open().map(|open| open.showing) == Some(Showing::Menu) {
                            handle.close_menu();
                        }
                    },
                }
            }
        }
    }
}
