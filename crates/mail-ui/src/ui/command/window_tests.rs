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

/// Render until the markup holds what `done` looks for, keeping what was drawn in `seen`.
async fn drawn_when(dom: &mut VirtualDom, seen: &mut Seen, done: impl Fn(&str) -> bool) -> String {
    for _ in 0..100 {
        let more = crate::ui::fixtures::settle_quiet_seen(dom).await;
        *seen = std::mem::take(seen).merge(more);
        let page = dioxus_ssr::render(dom);
        if done(&page) {
            return page;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("never drawn:\n{}", dioxus_ssr::render(dom));
}

/// ⌘K › Edit a Template… and the first template listed: its sheet, and what it drew.
async fn template_sheet(dom: &mut VirtualDom) -> Seen {
    chord(
        dom,
        "k",
        crate::ui::fixtures::PRIMARY,
        ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    let mut seen = drain_seen(dom);
    let field = *seen
        .all("aria-label", LABEL)
        .last()
        .expect("the panel's field");
    type_into(dom, field, "edit a template");
    until(dom, "edit a template", |page| {
        words(page)
            .split_once(COMMANDS)
            .is_some_and(|(_, commands)| commands.starts_with(menus::EDIT_TEMPLATE))
    })
    .await;
    let _ = chord(dom, "Enter", Modifiers::empty(), field).merge(drain_seen(dom));
    until(dom, "the templates", |page| has(page, "Weekly")).await;
    let mut seen = chord(dom, "Enter", Modifiers::empty(), field).merge(drain_seen(dom));
    drawn_when(dom, &mut seen, |page| {
        has(page, "data-answer=\"save-template\"")
    })
    .await;
    seen
}

/// A template's sheet left as it opened closes at once; changed, Cancel and closing
/// the window ask first.
#[tokio::test]
async fn a_changed_template_sheet_asks_before_it_is_left() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::realistic().await;
    let client = crate::ui::fixtures::client(&store);
    let draft = mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::compose::draft_new(
            &mut write,
            crate::ui::fixtures::acct_account(),
            &[],
            "Weekly notes",
            "Here is what moved.",
            jiff::Timestamp::now(),
            &mail_logic::compose::Writing::PLAIN,
        )
        .await
        .unwrap_or_else(|why| panic!("a new draft: {why}"))
    });
    client
        .template()
        .save(draft.id, "Weekly", jiff::Timestamp::now())
        .await
        .unwrap_or_else(|why| panic!("not kept: {why}"));
    let mut dom = VirtualDom::new(App).with_root_context(client);
    rebuild_settled(&mut dom).await;
    let guard = dom.in_scope(
        crate::ui::fixtures::opened(),
        dioxus::core::consume_context::<crate::settings::unsaved::Guard>,
    );
    let may_close =
        |dom: &VirtualDom| dom.in_scope(crate::ui::fixtures::opened(), || guard.may_close(|| ()));
    let sheet = "data-answer=\"save-template\"";
    let asked = mail_ui_model::copy::confirm::DISCARD_CHANGES;

    let mut seen = template_sheet(&mut dom).await;
    assert!(may_close(&dom), "nothing changed, and closing asked");
    let cancel = *seen.all("data-sheet", "close").last().expect("Cancel");
    click(&mut dom, cancel);
    let page = drawn_when(&mut dom, &mut seen, |page| !has(page, sheet)).await;
    assert!(
        !has(&page, asked),
        "asked about an unchanged sheet:\n{page}"
    );

    let mut seen = template_sheet(&mut dom).await;
    let name = *seen
        .all("aria-label", mail_ui_model::copy::fields::NAME)
        .last()
        .expect("the name's field");
    type_into(&mut dom, name, "Weekly report");
    let cancel = *seen.all("data-sheet", "close").last().expect("Cancel");
    click(&mut dom, cancel);
    let page = drawn_when(&mut dom, &mut seen, |page| has(page, asked)).await;
    assert!(has(&page, sheet), "the sheet went unasked:\n{page}");
    assert!(!may_close(&dom), "it closed over a changed template");
}
