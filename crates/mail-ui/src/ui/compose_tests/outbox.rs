//! A draft in the outbox is read and not written, and a file can be taken off a draft.

use super::later::held_as;
use super::*;
use crate::compose::composer::page::{Float, Guard};
use crate::compose::composer::recipients::typed;
use crate::ui::fixtures::{click, seeded};
use mail_logic::editor::Doc;
use mail_ui_kit::lines::List;
use mail_ui_model::copy;

#[tokio::test]
async fn a_queued_draft_is_read_and_is_written_again_once_it_is_cancelled() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    held_as(&client, &store, draft.id, SendState::Queued).await;

    let (mut window, _seen) = Window::open(client.clone(), draft.clone(), None).await;
    let markup = window.settled().await;
    assert!(
        markup.contains(copy::status::WAITING_TO_LEAVE),
        "nothing says it waits:\n{markup}"
    );
    assert!(
        markup.contains(copy::menus::CANCEL_SENDING),
        "no way to take it back:\n{markup}"
    );
    assert!(
        !markup.contains("c-body"),
        "a queued message can be typed in:\n{markup}"
    );

    // Cancelled from somewhere else: the page follows.
    held_as(&client, &store, draft.id, SendState::Editing).await;
    let mut seen = crate::ui::fixtures::Seen::default();
    let markup = window
        .drawn_until(&mut seen, |markup| markup.contains("c-body"))
        .await;
    assert!(!markup.contains(copy::status::WAITING_TO_LEAVE), "{markup}");
}

#[tokio::test]
async fn an_attached_file_is_taken_off_by_its_cross() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    client
        .compose()
        .attach_bytes(draft.id, "note.txt", b"hello", jiff::Timestamp::now())
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    let stored = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("{why}"));

    let (mut window, seen) = Window::open(client.clone(), stored, None).await;
    let page = window.page();
    let (name, size) = window.dom.in_runtime(|| page.peek().attached[0].clone());
    click(
        &mut window.dom,
        seen.one("aria-label", &format!("Remove TXT · {name} · {size}")),
    );
    let markup = window.settled().await;
    assert!(!markup.contains("note.txt"), "{markup}");
    let kept = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    assert!(kept.attachments.is_empty(), "{:?}", kept.attachments);
}

#[test]
fn the_missing_file_warning_goes_with_the_words_that_raised_it() {
    let mut page = page_of("");
    page.session.doc = Doc::from_text("See the attachment.");
    page.guard = Guard::Warn;
    page.touch();
    assert_eq!(
        page.guard,
        Guard::Warn,
        "the words still say a file is attached"
    );
    page.session.doc = Doc::from_text("Nothing.");
    page.touch();
    assert_eq!(page.guard, Guard::Clear);
}

#[tokio::test]
async fn a_pasted_list_becomes_chips_and_what_is_no_address_stays() {
    let (store, _dir) = seeded().await;
    let client = crate::ui::fixtures::client(&store);
    let held = held(page_of(""));
    typed(
        held.page,
        List::Cc,
        "a1@example.test\nnot an address\na2@example.test; a3@example.test".to_owned(),
        &client,
    )
    .await;
    let page = held.page.peek();
    let chips: Vec<&str> = page.cc.iter().map(|chip| chip.address.as_str()).collect();
    assert_eq!(
        chips,
        ["a1@example.test", "a2@example.test", "a3@example.test"]
    );
    assert_eq!(page.typed(List::Cc), "not an address");
    assert_eq!(page.float, Float::Closed);
}
