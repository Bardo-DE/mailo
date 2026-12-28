//! Settings › Spaces over the reference fixture: the list of Spaces, a Space's page pushed from
//! its row, and each of the page's edits written to the Spaces file the other windows read. Dragging
//! a Space into a new place is a lane (`tests/app/lanes/spaces.rs`): it takes a real pointer.

use crate::ui::fixtures::{Work, chord, click, type_into, work};
use crate::ui::settings_tests::window::{opened_on, settled};
use dioxus::core::VirtualDom;
use dioxus::prelude::Modifiers;
use mail_ui_kit::space::{Spaces, stored};
use mail_ui_kit::view::PageId;
use mail_ui_model::copy;
use ui_components::style::appearance::theme::Theme;
use ui_components::style::space::presets::PRESETS;

/// The Spaces as the file holds them now.
fn on_disk(built: &Work) -> Spaces {
    stored(&built.dirs).expect("the Spaces were written")
}

/// The Settings window on the Spaces page, with the first Space's page pushed.
async fn first_space(built: &Work) -> (VirtualDom, crate::ui::fixtures::Seen) {
    let (mut dom, seen) = opened_on(built, PageId::SPACES).await;
    let page = dioxus_ssr::render(&dom);
    let at = page.find("spaces-pane-open-").expect("a Space's row");
    let id: String = page[at..].chars().take_while(|c| *c != '"').collect();
    let seen = click(&mut dom, seen.one("id", &id)).merge(settled(&mut dom).await);
    (dom, seen)
}

#[tokio::test]
async fn a_space_s_page_has_its_name_colour_theme_and_accounts_and_no_delete_when_it_is_the_last() {
    let built = work().await;
    let (dom, _) = first_space(&built).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("value=\"Work\""), "the name's field: {page}");
    assert_eq!(
        page.matches("class=\"ds-preset\"").count(),
        PRESETS.len(),
        "{page}"
    );
    assert!(
        page.contains("aria-label=\"Custom\""),
        "Custom, after the presets: {page}"
    );
    assert!(page.contains(copy::fields::APPEARANCE), "{page}");
    assert!(
        page.contains("role=\"switch\""),
        "a switch for each account: {page}"
    );
    assert!(
        !page.contains(copy::controls::DELETE_SPACE),
        "the last Space offers Delete: {page}"
    );
}

#[tokio::test]
async fn a_colour_is_picked_with_the_keyboard() {
    let built = work().await;
    for (key, index) in [("Enter", 2), (" ", 3)] {
        let (mut dom, seen) = first_space(&built).await;
        let swatch = seen.one("aria-label", PRESETS[index].name);
        chord(&mut dom, key, Modifiers::empty(), swatch);
        settled(&mut dom).await;
        assert_eq!(
            on_disk(&built).current().look.dots,
            PRESETS[index].dots,
            "{key:?} did not pick the colour"
        );
    }
}

#[tokio::test]
async fn a_colour_and_a_theme_picked_are_written() {
    let built = work().await;
    let (mut dom, seen) = first_space(&built).await;
    click(&mut dom, seen.one("aria-label", PRESETS[2].name));
    let after = on_disk(&built);
    assert_eq!(
        after.current().look.dots,
        PRESETS[2].dots,
        "the colour was not kept"
    );
    let seen = settled(&mut dom).await.onto(seen);
    // System, Light, Dark.
    click(
        &mut dom,
        seen.after("aria-label", copy::fields::APPEARANCE, "aria-checked")[2],
    );
    assert_eq!(
        on_disk(&built).current().look.theme,
        Theme::Dark,
        "the theme was not kept"
    );
}

/// The number of Spaces the list draws a row for.
fn rows(dom: &VirtualDom) -> usize {
    dioxus_ssr::render(dom).matches("spaces-pane-open-").count()
}

/// New Space opens a page for a Space that is not there yet: nothing is added until Create
/// Space, and then it is, named and tinted as drafted, and the pane goes back to the list.
#[tokio::test]
async fn a_new_space_is_added_only_by_create_space() {
    let built = work().await;
    let (mut dom, seen) = opened_on(&built, PageId::SPACES).await;
    let before = rows(&dom);
    let seen = click(
        &mut dom,
        seen.one("aria-label", copy::controls::NEW_SPACE_ROW),
    )
    .merge(settled(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    let name = format!("Space {}", before + 1);
    assert!(
        page.contains(&format!("value=\"{name}\"")),
        "its page: {page}"
    );
    assert_eq!(
        stored(&built.dirs).map_or(before, |spaces| spaces.count()),
        before,
        "a Space was added before Create Space"
    );
    let seen = type_into(
        &mut dom,
        seen.one("aria-label", copy::fields::SPACE_NAME),
        "Travel",
    )
    .onto(seen);
    click(
        &mut dom,
        seen.one("aria-label", copy::controls::CREATE_SPACE),
    );
    let after = on_disk(&built);
    assert_eq!(after.count(), before + 1, "Create Space added nothing");
    assert_eq!(
        after.list().last().map(|space| space.name.as_str()),
        Some("Travel")
    );
    assert_eq!(
        rows(&dom),
        before + 1,
        "the pane did not go back to the list"
    );
}

/// A new Space's page left with back, or with its name blank, adds nothing; with something typed
/// into it, back asks before it lets that go.
#[tokio::test]
async fn a_new_space_left_or_unnamed_is_not_added() {
    let built = work().await;
    let (mut dom, seen) = opened_on(&built, PageId::SPACES).await;
    let before = rows(&dom);
    let seen = click(
        &mut dom,
        seen.one("aria-label", copy::controls::NEW_SPACE_ROW),
    )
    .merge(settled(&mut dom).await);
    let seen = type_into(
        &mut dom,
        seen.one("aria-label", copy::fields::SPACE_NAME),
        " ",
    )
    .onto(seen);
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(copy::errors::SPACE_NEEDS_A_NAME),
        "no error: {page}"
    );
    click(
        &mut dom,
        seen.one("aria-label", copy::controls::CREATE_SPACE),
    );
    let count = || stored(&built.dirs).map_or(before, |spaces| spaces.count());
    assert_eq!(count(), before, "a Space with no name was added");
    let back = seen.one("id", "spaces-pane-back-detail");
    let asked = click(&mut dom, back).merge(settled(&mut dom).await);
    assert!(
        dioxus_ssr::render(&dom).contains(copy::confirm::DISCARD_CHANGES),
        "back dropped what was typed without asking"
    );
    let discard = *asked
        .all("data-role", "destructive")
        .last()
        .expect("the alert's Discard Changes");
    click(&mut dom, discard);
    assert_eq!(rows(&dom), before, "back added the Space");
    assert_eq!(count(), before, "back added the Space");
}

/// A Space made with Create Space can be deleted from its page, after asking.
#[tokio::test]
async fn a_new_space_can_be_deleted_after_asking() {
    let built = work().await;
    let (mut dom, seen) = opened_on(&built, PageId::SPACES).await;
    let before = rows(&dom);
    let seen = click(
        &mut dom,
        seen.one("aria-label", copy::controls::NEW_SPACE_ROW),
    )
    .merge(settled(&mut dom).await);
    let seen = click(
        &mut dom,
        seen.one("aria-label", copy::controls::CREATE_SPACE),
    )
    .merge(settled(&mut dom).await)
    .onto(seen);
    let name = format!("Space {}", before + 1);
    let mut opened = click(
        &mut dom,
        seen.one("aria-label", &copy::aria::details_for(&name)),
    );
    // The page is pushed on the UI kit's clock, which a quiet window may still be ahead of.
    let ask = copy::confirm::delete_space(&name);
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut opened,
        std::time::Duration::from_millis(80),
        crate::ui::fixtures::WAIT_BOUND,
        |dom| dioxus_ssr::render(dom).contains(&ask),
    )
    .await;
    let seen = opened.onto(seen);
    let delete = seen.one("aria-label", &ask);
    let seen = click(&mut dom, delete).merge(settled(&mut dom).await);
    assert_eq!(on_disk(&built).count(), before + 1, "deleted before asking");
    assert!(
        dioxus_ssr::render(&dom).contains(copy::confirm::DELETE_SPACE_KEEPS),
        "no question"
    );
    // The alert's destructive button, drawn after the page's own.
    let confirm = *seen
        .all("data-role", "destructive")
        .last()
        .expect("the alert's Delete");
    click(&mut dom, confirm);
    assert_eq!(on_disk(&built).count(), before, "the Space stayed");
    assert!(
        dioxus_ssr::render(&dom).contains(copy::controls::NEW_SPACE_ROW),
        "the pane went back to the list"
    );
}

#[tokio::test]
async fn the_window_opens_on_the_space_s_page_it_is_asked_for() {
    let built = work().await;
    let first = on_disk(&built).current().id;
    let asked = mail_ui_kit::settings_at::SettingsAsked::default();
    asked.ask(mail_ui_kit::settings_at::SettingsAt::Space(first));
    crate::ui::fixtures::dispatching();
    let mut dom = VirtualDom::new(crate::ui::settings::settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(asked);
    let _ = crate::ui::fixtures::rebuild_into(&mut dom).merge(settled(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("data-page=\"Spaces\""), "{page}");
    assert!(
        page.contains("value=\"Work\""),
        "not on the Space's page: {page}"
    );
}
