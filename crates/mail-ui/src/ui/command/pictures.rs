//! The search panel drawn alone for a test: open over a text, with the signals a test reads
//! back.

use super::*;
use mail_ui_kit::view::Shell;
use std::cell::Cell;
use ui_components::prelude::*;

thread_local! {
    static HELD: Cell<Option<Held>> = const { Cell::new(None) };
}

/// The signals a test reads back from [`BarAlone`].
#[derive(Clone, Copy)]
pub(in crate::ui) struct Held {
    pub shell: Signal<Shell>,
    pub side_hidden: Signal<bool>,
}

/// What the last [`BarAlone`] drawn holds.
pub(in crate::ui) fn held() -> Held {
    HELD.with(Cell::get)
        .unwrap_or_else(|| panic!("no search panel was drawn"))
}

/// The search panel alone, up over `typed`, inside a the UI kit root as the window has it: the panel
/// floats in the root's overlay.
#[component]
pub(in crate::ui) fn BarAlone(typed: String) -> Element {
    // The window's keymap with mailo's actions in it, as `App` makes it: ⌘K is one of them.
    let _keys = mail_ui_kit::actions::use_registered();
    let shell = use_signal(|| Shell {
        search: typed.clone(),
        bar: Bar::Open(mail_ui_kit::view::BarOpen::over(String::new())),
        ..Shell::default()
    });
    let side_hidden = use_signal(|| false);
    HELD.with(|slot| slot.set(Some(Held { shell, side_hidden })));
    let pages = use_signal(|| 1u32);
    let in_a_field = use_signal(|| false);
    let spaces = use_signal(|| mail_ui_kit::space::first_run(&[]));
    rsx! {
        Ds {
            appearance: Appearance::default(),
            material: Material::Window,
            stylesheet: ui_components::assembly::ds::Inject::Host,
            Spotlight { shell, pages, in_a_field, side_hidden, spaces }
        }
    }
}
