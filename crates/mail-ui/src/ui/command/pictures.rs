//! The search panel drawn alone for a test: open over a text, with the signals a test reads
//! back, and beside a label menu for the stylesheet test.

use super::*;
use mail_core::client::search::Source as _;
use mail_domain::Filter;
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

/// The search panel open on `dana`, and a label menu, so the stylesheet test sees those
/// classes.
#[component]
pub(in crate::ui) fn OpenMenus() -> Element {
    let client = mail_ui_kit::live::use_client();
    // Read off the frame, as the window reads: the first draw has neither labels nor a
    // conversation.
    let loaded = use_resource(move || {
        let client = client.clone();
        async move {
            let known = client.query().known_labels().await;
            let summary = match client.source().read().await {
                Ok(mut read) => mail_core::client::search::StoreSource(&mut read)
                    .listed(
                        &Filter::All,
                        mail_core::client::search::first(1),
                        jiff::Timestamp::now(),
                    )
                    .await
                    .into_iter()
                    .next(),
                Err(why) => panic!("the store could not be read: {why}"),
            };
            (known, summary)
        }
    });
    let mut shell = use_signal(Shell::default);
    use_effect(move || {
        if let Some((known, _)) = &*loaded.read() {
            shell.write().labels = known.clone();
        }
    });
    // Nothing is read yet on the first draw: no menu, until there is a conversation to be its.
    let summary = loaded.read().clone().and_then(|(_, summary)| summary);
    rsx! {
        BarAlone { typed: "dana".to_owned() }
        Ds {
            appearance: Appearance::default(),
            material: Material::Window,
            stylesheet: ui_components::assembly::ds::Inject::Host,
            // the UI kit's menu, floating in the root's overlay.
            if let Some(summary) = summary {
                {
                    let id = summary.id;
                    rsx! { mail_ui_kit::menus::LabelMenu { id, summary, shell, anchor: None } }
                }
            }
        }
    }
}
