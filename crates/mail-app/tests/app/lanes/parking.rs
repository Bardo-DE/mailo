//! Lane 22: what is typed reaches the store whatever takes the page: another conversation, at
//! once, inside the autosave's delay or after it, and the window going. A reply left so waits
//! under its conversation.

use super::drive::{Drive, Key, PRIMARY};
use super::look::chips;
use super::window::{INBOX, Window, account, ms};
use std::time::{Duration, Instant};

const REPLY: &str = ".inline-reply";
const WORDS: &str = "half written";

/// The window with a reply to the first conversation open and [`WORDS`] typed in it.
async fn replying() -> Window {
    let mut window = Window::open(async |_| {}).await;
    window.open_subject(INBOX[0].1);
    window.press(&[], Key::Char('r'), 1);
    window.until("the reply's body has the keyboard", |h| {
        h.is_focused(&format!("{REPLY} .c-body"))
    });
    window.type_text(WORDS);
    window
}

/// Whether a stored draft holds [`WORDS`].
async fn stored(client: &mail_core::client::Client) -> bool {
    client
        .stored()
        .drafts(account())
        .await
        .expect("the drafts read")
        .iter()
        .any(|draft| draft.text.contains(WORDS))
}

/// Go to another conversation, see the words stored and the reply gone from it, then come back
/// to find the reply as it was left.
async fn leave_and_return(window: &mut Window) {
    window.open_subject(INBOX[2].1);
    window.until("the reply is not under another conversation", |h| {
        h.count(&format!("{REPLY} .c-body")) == 0
    });
    window
        .until_stored("the words reach the store", async |client| {
            stored(client).await
        })
        .await;
    assert!(
        window
            .text(".list")
            .contains(mail_ui_model::copy::status::REPLY_DRAFT),
        "the row does not say a reply waits: {}",
        window.text(".list")
    );
    window.open_subject(INBOX[0].1);
    window.until("the reply is there again, with its words", |h| {
        h.text_of(&format!("{REPLY} .c-body"))
            .is_some_and(|body| body.contains(WORDS))
    });
}

#[test]
fn a_reply_left_at_once_keeps_its_words() {
    crate::lane(async move {
        let mut window = replying().await;
        leave_and_return(&mut window).await;
    });
}

#[test]
fn a_reply_left_inside_the_autosaves_delay_keeps_its_words() {
    crate::lane(async move {
        let mut window = replying().await;
        window.harness.advance(ms(200));
        leave_and_return(&mut window).await;
    });
}

#[test]
fn a_reply_left_after_the_autosave_keeps_its_words() {
    crate::lane(async move {
        let mut window = replying().await;
        window
            .until_stored("autosave writes the words", async |client| {
                stored(client).await
            })
            .await;
        leave_and_return(&mut window).await;
    });
}

#[test]
fn closing_the_window_at_once_keeps_the_words() {
    crate::lane(async move {
        let window = replying().await;
        let (client, _dir) = window.close();
        let deadline = Instant::now() + super::settle::WAIT_BOUND;
        while !stored(&client).await {
            assert!(
                Instant::now() < deadline,
                "the words never reached the store"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
}

#[test]
fn a_draft_is_opened_from_drafts_by_keyboard_and_drawn_as_a_page() {
    crate::lane(async move {
        let mut window = replying().await;
        window.press(&[], Key::Escape, 1);
        window.until("Esc parks the reply", |h| h.count(".c-body") == 0);
        window.click(".ds-row[*|data-place=\"Drafts\"]");
        window.until("Drafts lists it", |h| h.count(".list .ds-list-item") == 1);
        // Down rests on the row and Return opens it, with no press of the pointer on it.
        // The list takes the keyboard by a press on its empty foot, not on the row.
        let list = window
            .harness
            .rect(".list [*|role=listbox]")
            .expect("the list is drawn");
        window.harness.click(ui_components::prelude::Point {
            x: ui_components::prelude::Px(list.origin.x.0 + list.size.width.0 / 2.0),
            y: ui_components::prelude::Px(list.origin.y.0 + list.size.height.0 - 8.0),
        });
        window.harness.advance(ms(100));
        window.press(&[], Key::Down, 1);
        window.press(&[], Key::Enter, 1);
        // Away from its conversation a reply is a whole page, with its subject.
        window.until("Return opens the draft as a page", |h| {
            h.count(".cpage .c-title input") == 1
                && h.text_of(".cpage .c-body")
                    .is_some_and(|body| body.contains(WORDS))
        });
    });
}

#[test]
fn tab_takes_the_suggested_person_and_leaves_no_menu_behind() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.press(&[PRIMARY], Key::Char('n'), 1);
        window.until("To has the keyboard", |h| {
            h.is_focused(".cpage .c-props [*|data-row=to] input")
        });
        window.type_text("gra");
        window.until("the book offers Grace", |h| h.count(".ds-menu") == 1);
        window.press(&[], Key::Tab, 1);
        window.until("the menu is gone", |h| h.count(".ds-menu") == 0);
        assert_eq!(
            chips(&window.harness, ".cpage .c-props [*|data-row=to]"),
            1,
            "Tab did not take Grace"
        );
    });
}

#[test]
fn a_press_under_the_text_is_a_press_in_the_body() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.press(&[PRIMARY], Key::Char('n'), 1);
        window.until("a new message", |h| h.count(".cpage .c-body") == 1);
        window.click(".cpage .c-title input");
        let page = window
            .harness
            .rect(".cpage .c-main")
            .expect("the page is drawn");
        window.harness.click(ui_components::prelude::Point {
            x: ui_components::prelude::Px(page.origin.x.0 + 100.0),
            y: ui_components::prelude::Px(page.origin.y.0 + page.size.height.0 - 40.0),
        });
        window.harness.advance(ms(100));
        window.type_text("down here");
        assert!(
            window.text(".cpage .c-body").contains("down here"),
            "the words went elsewhere: {}",
            window.text(".cpage .c-body")
        );
    });
}
