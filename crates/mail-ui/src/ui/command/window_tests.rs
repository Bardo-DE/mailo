//! The panel in the whole window: the toolbar's magnifier brings it up with the keyboard in its
//! field, and a command run from it opens what it names.

use super::bar_tests::{has, until, words};
use super::sections::COMMANDS;
use super::*;
use crate::ui::app::App;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, Seen, chord, click, dispatching, drain_seen, rebuild_settled, type_into, work,
};
use dioxus::core::{ElementId, VirtualDom};
use dioxus::html::input_data::keyboard_types::Modifiers;
use mail_ui_kit::host::{Ask, Recorder};
use mail_ui_model::copy::menus;

/// The window over the reference fixture, with a recorder for what it asks of its host.
async fn window(recorder: &Recorder) -> (VirtualDom, crate::ui::fixtures::Work, Seen) {
    dispatching();
    let built = work().await;
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(recorder.host());
    let seen = rebuild_settled(&mut dom).await;
    (dom, built, seen)
}

#[tokio::test]
async fn a_press_on_the_toolbars_magnifier_brings_up_the_panel() {
    let recorder = Recorder::default();
    let (mut dom, _built, seen) = window(&recorder).await;
    click(&mut dom, seen.one("aria-label", BOX_LABEL));
    assert!(
        recorder.asked().contains(&Ask::FocusAll(FIELD)),
        "the magnifier asked for {:?}",
        recorder.asked()
    );
    let page = until(&mut dom, "the magnifier", |page| {
        has(page, &format!("aria-label=\"{LABEL}\""))
    })
    .await;
    assert!(has(&page, "class=\"ds-search-card\""), "{page}");
}

/// "tidy" in ⌘K finds Tidy Up…, and Return opens its sheet in place of the panel.
#[tokio::test]
async fn tidy_up_is_a_command() {
    let recorder = Recorder::default();
    let (mut dom, _built, _seen) = window(&recorder).await;
    chord(
        &mut dom,
        "k",
        crate::ui::fixtures::PRIMARY,
        ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    let seen = drain_seen(&mut dom);
    let field = *seen
        .all("aria-label", LABEL)
        .last()
        .expect("the panel's field");
    type_into(&mut dom, field, "tidy");
    until(&mut dom, "tidy", |page| {
        words(page)
            .split_once(COMMANDS)
            .is_some_and(|(_, commands)| commands.starts_with(menus::TIDY_UP))
    })
    .await;
    let _ = chord(&mut dom, "Enter", Modifiers::empty(), field).merge(drain_seen(&mut dom));
    let page = until(&mut dom, "Enter", |page| {
        has(page, "data-answer=\"archive\"")
    })
    .await;
    assert!(
        !has(&page, "class=\"ds-search-card\""),
        "the panel stayed up:\n{page}"
    );
    assert!(
        has(&page, "data-answer=\"archive\""),
        "no Tidy Up sheet:\n{page}"
    );
}
