//! The To field's people menu, against a real contact book: its order is the book's, it leaves
//! out whoever is already on the message, and it never offers the user their own address or a
//! no-reply sender — and the ⌘K menu names the same people for the same text.

use super::*;
use crate::compose::composer::page::Float;
use crate::compose::composer::recipients::{people_items, pick_person, typed};
use crate::ui::settings_tests::contacts::{ADDED, HEARD, ME, NO_REPLY, WRITTEN, the_book};
use mail_ui_kit::lines::List;

fn keys(page: &Page, list: List) -> Vec<String> {
    people_items(page, list)
        .into_iter()
        .map(|item| item.key)
        .collect()
}

/// What the book itself answers for `text`, best first.
async fn book_order(client: &Client, text: &str) -> Vec<String> {
    client
        .stored()
        .contacts_matching(text, mail_ui_kit::book::SUGGESTED)
        .await
        .unwrap_or_else(|why| panic!("the book: {why}"))
        .into_iter()
        .map(|contact| contact.address)
        .collect()
}

#[tokio::test]
async fn the_people_menu_is_the_books_order_less_whoever_is_on_the_message() {
    let (store, _dir) = the_book().await;
    let client = crate::ui::fixtures::client(&store);
    let held = held(Page::of(&draft_of(""), Vec::new(), Vec::new()));
    let mut page = held.page;
    let before = keys(&page.peek(), List::To);
    assert_eq!(
        before,
        Vec::<String>::new(),
        "a menu before anything was typed"
    );

    typed(page, List::To, "da".to_owned(), client.clone()).await;
    let offered = keys(&page.peek(), List::To);
    assert_eq!(offered, book_order(&client, "da").await);
    // Written to twice outranks heard from once, and the hand-added entry is offered at all.
    for (address, why) in [
        (WRITTEN, "written to"),
        (ADDED, "added"),
        (HEARD, "heard from"),
    ] {
        assert!(offered.contains(&address.to_owned()), "{why}: {offered:?}");
    }
    let rank = |address: &str| offered.iter().position(|one| one == address);
    assert!(rank(WRITTEN) < rank(HEARD), "{offered:?}");
    for (address, why) in [(ME, "the user's own"), (NO_REPLY, "a no-reply sender")] {
        assert!(
            !offered.contains(&address.to_owned()),
            "{why} offered: {offered:?}"
        );
    }
    assert_eq!(
        page.peek().float,
        Float::People {
            list: List::To,
            active: 0
        }
    );

    // Picking one puts it on the message; typing the same text again leaves it out.
    pick_person(&mut page.write(), List::To, WRITTEN);
    assert_eq!(page.peek().to.len(), 1);
    typed(page, List::Cc, "da".to_owned(), client.clone()).await;
    let without: Vec<String> = offered
        .iter()
        .filter(|one| one.as_str() != WRITTEN)
        .cloned()
        .collect();
    assert_eq!(keys(&page.peek(), List::Cc), without);
}

/// The page with "r" typed in To and the book's people under it, laid out by the real app.
async fn with_the_menu_open() -> (String, tempfile::TempDir) {
    super::render::window_with(async |mut page, store| {
        page.write().subject = "Offsite, Friday".to_owned();
        typed(
            page,
            List::To,
            "r".to_owned(),
            crate::ui::fixtures::client(store),
        )
        .await;
    })
    .await
}

/// A letter typed in To opens the people menu in the window.
#[tokio::test]
async fn a_letter_in_to_opens_the_people_menu() {
    let (markup, _root) = with_the_menu_open().await;
    assert!(
        markup.contains(r#"role="menu""#),
        "no people menu:\n{markup}"
    );
}

#[tokio::test]
async fn ctrl_t_names_the_same_people_as_the_to_field_for_the_same_text() {
    let (store, _dir) = the_book().await;
    let client = crate::ui::fixtures::client(&store);
    for text in ["da", "dan", "okafor", "quinn", "example"] {
        let held = held(Page::of(&draft_of(""), Vec::new(), Vec::new()));
        typed(held.page, List::To, text.to_owned(), client.clone()).await;
        let composer = keys(&held.page.peek(), List::To);
        let menu = crate::ui::command::tests::people_for(&store, text).await;
        assert!(!composer.is_empty(), "{text}: nobody in the composer");
        // ⌘K draws three people, four when one is the top hit; the composer up to eight.
        // Up to three, the lists are the same list.
        if composer.len() <= 3 {
            assert_eq!(menu, composer, "{text}");
        } else {
            assert!(menu.len() == 3 || menu.len() == 4, "{text}: {menu:?}");
            assert_eq!(menu, composer[..menu.len()], "{text}");
        }
    }
}
