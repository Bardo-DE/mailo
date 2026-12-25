//! The sidebar's one menu, under the chevron at the right of the foot: Tidy Up…, Profiles… where
//! there are several, Settings, the sidebar's own toggle, the keyboard shortcuts and Report a
//! Problem.
//!
//! Everything else the foot once listed has a home of its own: what was opened lately and the
//! drafts put aside are ⌘K's Recent, History is in ⌘K, and New Space is in the Space's menu, a
//! right click on the foot. What the rows are is data ([`menu_items`]) and pure, so a table test
//! can say what the menu lists; [`MoreMenu`] draws the button and acts on a pick.

use crate::ui::command::{
    Acts, Command, KeyboardShortcuts, Profiles, ReportProblem, Settings, Sidebar, TidyUp, perform,
};
use dioxus::prelude::*;
use mail_ui_kit::actions::{tip, tip_standard};
use mail_ui_kit::view::Shortcut;
use mail_ui_kit::widgets::pull_down_button::{PullDownButton, PullDownFace};
use mail_ui_model::copy;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// The menu's rows: Tidy Up…, Profiles… when there are `several`, Settings, the sidebar's toggle,
/// named by whether the sidebar is pinned open (`sidebar`), and the two of Help, the first with
/// the key that opens it (`help`).
pub(super) fn menu_items(
    sidebar: bool,
    several: bool,
    help: Option<ui_components::prelude::Shortcut>,
) -> Vec<MenuItem<&'static dyn Command>> {
    let shortcuts = row(&KeyboardShortcuts, KeyboardShortcuts.label());
    let toggle = if sidebar {
        copy::menus::HIDE_SIDEBAR
    } else {
        copy::menus::SHOW_SIDEBAR
    };
    let profiles = several.then(|| row(&Profiles, Profiles.label()));
    [row(&TidyUp, TidyUp.label()), MenuItem::Separator]
        .into_iter()
        .chain(profiles)
        .chain([
            row(&Settings, Settings.label())
                .with_key(tip_standard(keymap::StandardAction::Settings)),
            row(&Sidebar, toggle).with_key(tip_standard(keymap::StandardAction::ToggleSidebar)),
            MenuItem::Separator,
            match help {
                Some(keys) => shortcuts.with_key(keys),
                None => shortcuts,
            },
            row(&ReportProblem, ReportProblem.label()),
        ])
        .collect()
}

/// A row for `command`, drawn with the icon ⌘K gives it: the foot lists the same commands, so
/// they look alike in both. `name` is the row's words, which the sidebar's toggle changes with
/// its state.
fn row(command: &'static dyn Command, name: &str) -> MenuItem<&'static dyn Command> {
    MenuItem::new(command, name).with_image(MenuImage::Icon(command.icon()))
}

/// The chevron at the foot's right and the menu it opens: the UI kit's pull-down in its chevron face.
#[component]
pub(in crate::ui) fn MoreMenu(
    shell: Signal<mail_ui_kit::view::Shell>,
    pages: Signal<u32>,
    side: mail_ui_kit::side::Side,
) -> Element {
    let mut open = use_signal(|| false);
    let mut tool = use_signal(|| None::<MountedRef>);
    let profiles = mail_ui_kit::profiles::use_profiles();
    let items = if open() {
        menu_items(side.shown(), profiles.read().len() > 1, tip(Shortcut::Help))
    } else {
        Vec::new()
    };
    rsx! {
        PullDownButton::<&'static dyn Command> {
            face: PullDownFace::Chevron,
            items,
            open: Some(open()),
            on_open_change: move |to: bool| open.set(to),
            // A window with no renderer (the tests) has no rect to hang the menu from.
            anchor: Some(mail_ui_kit::menu::anchor_at(tool())),
            common: Common {
                aria_label: Some(copy::aria::SIDEBAR_MENU.to_owned()),
                mounted: Some(EventHandler::new(move |event: MountedEvent| {
                    tool.set(Some(MountedRef(event.data())));
                })),
                ..Common::default()
            },
            onpick: move |command: &'static dyn Command| {
                perform(
                    command,
                    Acts {
                        shell,
                        pages,
                        side,
                    },
                );
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::menu_items;
    use mail_ui_model::copy;

    #[test]
    fn the_menu_names_profiles_only_when_there_are_several() {
        let names = |several| {
            menu_items(true, several, None)
                .iter()
                .any(|item| format!("{item:?}").contains(copy::menus::PROFILES))
        };
        assert!(!names(false));
        assert!(names(true));
    }
}
