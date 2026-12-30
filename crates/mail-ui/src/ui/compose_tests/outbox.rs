//! A draft in the outbox is read and not written, and a file can be taken off a draft.

use super::later::held_as;
use super::*;
use crate::compose::composer::page::{Float, Guard, Lacking};
use crate::compose::composer::recipients::typed;
use crate::ui::fixtures::{click, press, seeded};
use mail_logic::editor::Doc;
use mail_ui_kit::lines::List;
use mail_ui_model::copy;

#[tokio::test]
async fn a_queued_draft_is_read_and_is_written_again_once_it_is_cancelled() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    held_as(&store, draft.id, SendState::Queued).await;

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
    held_as(&store, draft.id, SendState::Editing).await;
    let mut seen = crate::ui::fixtures::Seen::default();
    let markup = window
        .drawn_until(&mut seen, |markup| markup.contains("c-body"))
        .await;
    assert!(!markup.contains(copy::status::WAITING_TO_LEAVE), "{markup}");
}

/// One that will be tried again is still in the outbox as it was sealed: writing on it would
/// change nothing that leaves.
#[tokio::test]
async fn a_send_that_will_be_tried_again_is_read_and_offers_cancel() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    held_as(
        &store,
        draft.id,
        SendState::Failed {
            reason: "the server is busy".to_owned(),
            retry: Retry::After(std::time::Duration::from_secs(60)),
        },
    )
    .await;

    let (mut window, _seen) = Window::open(client.clone(), draft.clone(), None).await;
    let markup = window.settled().await;
    assert!(markup.contains("will try again"), "{markup}");
    assert!(markup.contains(copy::menus::CANCEL_SENDING), "{markup}");
    assert!(!markup.contains("c-body"), "{markup}");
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
    let name = window
        .dom
        .in_runtime(|| page.peek().attached[0].name.clone());
    click(
        &mut window.dom,
        seen.one("aria-label", &mail_ui_model::copy::aria::remove_file(&name)),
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

/// Two presses on one cross before the strip is drawn again, as a double click makes, take off
/// the one file.
#[tokio::test]
async fn a_cross_pressed_twice_takes_one_file_off() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    for (name, bytes) in [("first.txt", b"one"), ("second.txt", b"two")] {
        client
            .compose()
            .attach_bytes(draft.id, name, bytes, jiff::Timestamp::now())
            .await
            .unwrap_or_else(|why| panic!("{why}"));
    }
    let stored = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("{why}"));

    let (mut window, seen) = Window::open(client.clone(), stored, None).await;
    let cross = seen.one(
        "aria-label",
        &mail_ui_model::copy::aria::remove_file("first.txt"),
    );
    click(&mut window.dom, cross);
    click(&mut window.dom, cross);
    window.settled().await;
    let kept = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    let names: Vec<&str> = kept.attachments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["second.txt"]);
}

/// Escape straight after Send leaves the page, not the send: the message is queued and the pill
/// offers Undo.
#[tokio::test]
async fn a_page_left_as_it_is_sent_is_still_sent_and_can_be_undone() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        write.subject = "Friday".to_owned();
        write.touch();
    });
    window.render();

    let root = seen.one("class", "cpage");
    click(
        &mut window.dom,
        seen.one("aria-label", copy::controls::SEND),
    );
    press(
        &mut window.dom,
        "Escape",
        u32::try_from(root.raw()).unwrap_or_else(|why| panic!("{why}")),
    );
    let mut seen = crate::ui::fixtures::Seen::default();
    window
        .drawn_until(&mut seen, |markup| markup.contains("Sending in"))
        .await;
    let kept = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(kept.state, SendState::Queued);
}

/// A send the server refused can be got at from its pill: the words open the draft, which says
/// why over it.
#[tokio::test]
async fn a_refused_sends_pill_opens_the_draft_with_the_reason() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        write.subject = "Friday".to_owned();
    });
    window.render();
    let mut sent = click(
        &mut window.dom,
        seen.one("aria-label", copy::controls::SEND),
    );
    // The page folds and goes, and the pill stays.
    window
        .drawn_until(&mut sent, |markup| {
            markup.contains("Sending in") && !markup.contains("cpage")
        })
        .await;

    // Longer than the pill's two lines hold.
    let reason = format!("550 {}", "mailbox unavailable, ".repeat(10));
    held_as(
        &store,
        draft.id,
        SendState::Failed {
            reason: reason.clone(),
            retry: Retry::Fatal,
        },
    )
    .await;
    let mut refused = crate::ui::fixtures::Seen::default();
    window
        .drawn_until(&mut refused, |markup| markup.contains("Not sent: 550"))
        .await;
    let pill = dioxus_ssr::render(&window.dom);
    assert!(pill.contains("…</button>"), "cut with no mark:\n{pill}");
    click(
        &mut window.dom,
        refused.all("class", "ds-send-pill-open")[0],
    );
    let mut back = crate::ui::fixtures::Seen::default();
    let markup = window
        .drawn_until(&mut back, |markup| {
            markup.contains("c-body") && markup.contains(&format!("Not sent: {reason}"))
        })
        .await;
    assert!(
        !markup.contains("ds-send-pill"),
        "the pill stayed:\n{markup}"
    );
}

#[test]
fn the_missing_file_warning_goes_with_the_words_that_raised_it() {
    let mut page = page_of("");
    page.session.doc = Doc::from_text("See the attachment.");
    page.guard = Guard::Warn(Lacking::File);
    page.touch();
    assert_eq!(
        page.guard,
        Guard::Warn(Lacking::File),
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
        client.clone(),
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
