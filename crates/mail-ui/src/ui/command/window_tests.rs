//! The search in the whole window: ⌘K or the toolbar's magnifier brings up the panel with the
//! keyboard in its field, the toolbar holds no field while idle, and a search the panel leaves
//! behind is shown in the toolbar until it is cleared.

use super::bar_tests::{has, until, words};
use super::sections::COMMANDS;
use super::*;
use crate::ui::app::App;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, Seen, chord, click, dispatching, drain_seen, rebuild_settled, type_into, work,
};
use dioxus::html::input_data::keyboard_types::Modifiers;
use dioxus_core::{ElementId, VirtualDom};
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
async fn command_k_brings_up_the_panel_with_the_keyboard_in_its_field() {
    let recorder = Recorder::default();
    let (mut dom, _built, _seen) = window(&recorder).await;
    chord(
        &mut dom,
        "k",
        crate::ui::fixtures::PRIMARY,
        ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    assert!(
        recorder.asked().contains(&Ask::FocusAll(FIELD)),
        "⌘K asked for {:?}",
        recorder.asked()
    );
    // The panel is up over the empty search: what it offers before anything is typed.
    let page = until(&mut dom, "⌘K", |page| {
        has(page, &format!(">{COMMANDS}<")) && has(page, menus::NEW_MESSAGE)
    })
    .await;
    assert!(has(&page, "class=\"ds-search-card\""), "no panel:\n{page}");
    assert!(
        !has(&page, "class=\"ds-palette"),
        "⌘K still opened the palette"
    );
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

#[tokio::test]
async fn the_toolbar_holds_only_a_magnifier_and_the_sidebar_has_no_field() {
    let recorder = Recorder::default();
    let (dom, _built, _seen) = window(&recorder).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        !has(&page, "class=\"ds-command-pill"),
        "the sidebar still has its pill"
    );
    assert!(!has(&page, "Search or run a command"));
    let side = &page[page.find("class=\"ds-side").expect("the sidebar")..];
    let side = &side[..side.find("class=\"card").unwrap_or(side.len())];
    assert!(!side.contains("<input"), "the sidebar has a field:\n{side}");
    let head = &page[page.find("list-head").expect("the list's toolbar")..];
    let list = head.find("class=\"list\"").expect("the list");
    let head = &head[..list];
    assert!(
        head.contains(&format!("aria-label=\"{BOX_LABEL}\"")),
        "no magnifier in the toolbar:\n{head}"
    );
    // Idle, the toolbar has no field to type in and the panel is not drawn.
    assert!(!head.contains("<input"), "the toolbar has a field:\n{head}");
    assert!(!has(&page, &format!("aria-label=\"{LABEL}\"")));
    assert!(!has(&page, "class=\"ds-search-card\""));
}

/// Typed text with no row it names: Return leaves the panel for the list, which shows the mail
/// the search found, and the toolbar keeps the search shown until it is cleared.
#[tokio::test]
async fn return_on_a_search_leaves_it_in_the_list_until_it_is_cleared() {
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
    type_into(&mut dom, field, "review");
    // The list behind the panel shows the mail; the panel shows none of it.
    let page = until(&mut dom, "review", |page| {
        has(page, "Keyset cursors, not offsets")
            && page.find("class=\"ds-search-card\"").is_some_and(|card| {
                !page[card..].contains(&format!(">{}<", super::sections::PLACES))
            })
    })
    .await;
    let card = &page[page.find("class=\"ds-search-card\"").expect("the panel")..];
    assert!(
        !words(card).contains("Keyset cursors, not offsets"),
        "{card}"
    );
    let seen = chord(&mut dom, "Enter", Modifiers::empty(), field).merge(drain_seen(&mut dom));
    assert!(
        recorder.asked().contains(&Ask::FocusApp),
        "{:?}",
        recorder.asked()
    );
    let page = until(&mut dom, "Return", |page| {
        has(page, "Keyset cursors, not offsets")
    })
    .await;
    assert!(
        !has(&page, "class=\"ds-search-card\""),
        "the panel stayed up"
    );
    assert!(has(&page, "Keyset cursors, not offsets"), "{page}");
    let head = &page[page.find("list-head").expect("the list's toolbar")..];
    let head = &head[..head.find("class=\"list\"").unwrap_or(head.len())];
    assert!(
        head.contains(">review<"),
        "the toolbar hides the search:\n{head}"
    );
    assert!(head.contains(&format!("aria-label=\"{CLEAR_LABEL}\"")));
    // Clearing it lists the whole place again and puts the magnifier back.
    click(&mut dom, seen.one("aria-label", CLEAR_LABEL));
    crate::ui::fixtures::drain(&mut dom);
    let page = dioxus_ssr::render(&dom);
    let head = &page[page.find("list-head").expect("the list's toolbar")..];
    let head = &head[..head.find("class=\"list\"").unwrap_or(head.len())];
    assert!(
        !head.contains(&format!("aria-label=\"{CLEAR_LABEL}\"")),
        "{head}"
    );
    assert!(
        head.contains(&format!("aria-label=\"{BOX_LABEL}\"")),
        "{head}"
    );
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
