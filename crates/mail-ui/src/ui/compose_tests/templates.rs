//! Templates from the composer: saved from ⋯, listed, started from `/` on an empty page, deleted.

use mail_core::client::testing::Store;

use super::*;
use crate::compose::composer::page::Float;
use crate::compose::composer::templates::{
    EMOJI_KEY, SAVE_KEY, START_KEY, every, forget, page_slash_items, pick, save_named,
    template_rows,
};
use crate::ui::fixtures::{acct_account, seeded};
use mail_core::client::testing::SqliteStore;

fn fresh(store: &SqliteStore) -> Draft {
    mail_core::client::testing::core::compose::draft_new(
        store,
        acct_account(),
        &[],
        "",
        "",
        jiff::Timestamp::now(),
    )
    .unwrap_or_else(|why| panic!("a new draft: {why}"))
}

/// Open `/` at the caret, as typing it does.
fn slash(page: &mut Page) {
    type_text(page, "/");
    assert!(
        matches!(page.float, Float::Slash { .. }),
        "/ opened no menu: {:?}",
        page.float
    );
}

fn keys(items: &[mail_ui_kit::menu::MenuItem]) -> Vec<&str> {
    items.iter().map(|item| item.key.as_str()).collect()
}

#[test]
fn the_slash_menu_offers_a_template_only_while_the_body_is_empty() {
    let mut empty = page_of("");
    slash(&mut empty);
    let offered = page_slash_items(&empty);
    assert!(keys(&offered).contains(&START_KEY), "{:?}", keys(&offered));
    assert!(keys(&offered).contains(&EMOJI_KEY));
    // Saving is the foot's ⋯ › Save as Template…: one home for it.
    assert!(!keys(&offered).contains(&SAVE_KEY));

    let mut written = page_of("");
    type_text(&mut written, "Dear Dana, ");
    slash(&mut written);
    let offered = page_slash_items(&written);
    assert!(!keys(&offered).contains(&START_KEY), "{:?}", keys(&offered));

    // Typing narrows them like every other row.
    type_text(&mut written, "emoj");
    assert_eq!(keys(&page_slash_items(&written)), [EMOJI_KEY]);
}

#[test]
fn slash_emoji_opens_the_picker_and_the_slash_goes() {
    let mut page = page_of("");
    type_text(&mut page, "Hi ");
    slash(&mut page);
    assert!(pick(&mut page, EMOJI_KEY));
    assert_eq!(page.float, Float::EmojiPicker);
    assert_eq!(body(&page), "Hi ", "the typed / stays behind");
}

#[tokio::test]
async fn saved_listed_started_from_and_deleted() {
    let (store, _dir) = seeded();
    let draft = fresh(&store);
    let (window, _seen) = Window::open(
        crate::ui::fixtures::client(&store.clone()),
        draft.clone(),
        None,
    );
    let before = every(&crate::ui::fixtures::client(&store)).len();

    // Written, then kept from ⋯ under a name.
    let mut page = window.page();
    let said = window.dom.in_runtime(|| {
        let mut write = page.write();
        write.subject = "Weekly notes".to_owned();
        type_text(&mut write, "Here is what moved this week. ");
        write.float = Float::More;
        let act = crate::compose::composer::foot::pick_more(&mut write, SAVE_KEY);
        assert_eq!(act, crate::compose::composer::foot::More::Done);
        assert_eq!(write.float, Float::SaveTemplate(String::new()));
        write.float = Float::SaveTemplate("Weekly".to_owned());
        save_named(
            &crate::ui::fixtures::client(&store),
            &mut write,
            jiff::Timestamp::now(),
        )
    });
    assert_eq!(said.as_deref(), Ok("Saved as template “Weekly”"));
    let all = every(&crate::ui::fixtures::client(&store));
    assert_eq!(all.len(), before + 1, "nothing was kept");
    let kept = all
        .iter()
        .map(|(_, template)| template)
        .find(|template| template.name == "Weekly")
        .unwrap_or_else(|| panic!("no template called Weekly in {all:?}"))
        .clone();
    assert_eq!(kept.subject, "Weekly notes");
    assert!(
        !kept.text.contains('/'),
        "the / went into the template: {:?}",
        kept.text
    );
    let rows = template_rows(&all, "");
    let row = rows
        .iter()
        .find(|row| row.key == kept.id.to_string())
        .unwrap_or_else(|| panic!("the template has no row"));
    assert_eq!(row.name, "Weekly");
    assert!(
        row.help
            .as_deref()
            .is_some_and(|help| help.ends_with("· Here is what moved this week.")),
        "{:?}",
        row.help
    );

    // A new, empty page addressed to Dana starts from it.
    let blank = fresh(&store);
    let (mut window, _seen) = Window::open(
        crate::ui::fixtures::client(&store.clone()),
        blank.clone(),
        None,
    );
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        slash(&mut write);
        assert!(pick(&mut write, START_KEY));
    });
    let markup = window.render();
    assert!(markup.contains("Start from a template"), "{markup}");
    assert!(
        markup.contains(">Weekly<"),
        "the template is not listed:\n{markup}"
    );
    let drafts_before = store
        .drafts(acct_account())
        .map(|all| all.len())
        .unwrap_or(0);

    // Enter on the list, as the body hands it the key: the one template is the active row.
    let shell = window.shell;
    let taken = window.dom.in_scope(dioxus_core::ScopeId::APP, || {
        crate::compose::composer::templates::key(page, shell, "Enter")
    });
    assert!(taken, "the open list did not take Enter");
    window.render();

    let opened = window
        .dom
        .in_runtime(|| shell.peek().composing.as_ref().map(|open| open.draft))
        .unwrap_or_else(|| panic!("no page is open"));
    assert_ne!(opened, blank.id, "the empty page is still the one open");
    let started = store
        .draft(opened)
        .unwrap_or_else(|why| panic!("not persisted: {why}"));
    assert_eq!(started.subject, kept.subject);
    assert_eq!(started.text, kept.text);
    assert_eq!(
        started
            .to
            .iter()
            .map(|a| a.email.as_str())
            .collect::<Vec<_>>(),
        ["dana@example.test"],
        "the chosen To was not kept"
    );
    assert!(
        store.draft(blank.id).is_err(),
        "the empty draft was left behind"
    );
    assert_eq!(
        store
            .drafts(acct_account())
            .map(|all| all.len())
            .unwrap_or(0),
        drafts_before,
        "one draft in place of the other"
    );

    // And it goes, saying so.
    assert_eq!(
        forget(&crate::ui::fixtures::client(&store), &kept.id.to_string()).as_deref(),
        Ok("Deleted template “Weekly”")
    );
    assert_eq!(every(&crate::ui::fixtures::client(&store)).len(), before);
}
