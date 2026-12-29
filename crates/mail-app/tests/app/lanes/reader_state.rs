//! Lane 0, the reader over time and under the keyboard: a conversation left and come back to,
//! a reply arriving in the open one, the pane made narrower and wider, links within a message,
//! and the sender's card and an attachment's preview walked by key.

use mail_core::Store;
use mail_domain::ReadState;
use mail_ui_model::copy;
use ui_blitz::Extent;
use ui_components::base::press::PointerButton;
use ui_harness::Harness;

use super::drive::{Drive, Key};
use super::look::conversation;
use super::window::{Window, deliver, hours_ago, ms, subjects_of};

const THREAD: &str = "The offsite";
const OTHER: &str = "Lunch";
const WIDE: &str = "Fixed for eight hundred";
const TABLE: &str = "Figures";
const PARTS: &str = "A picture and a file";

/// The last message's frame.
const FRAME: &str = ".reader-body article.frame:last-of-type iframe.html";

/// The bytes of a one-pixel PNG.
const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

async fn letter(store: &Store, uidl: &str, headers: &str, body: &str) {
    let raw = format!(
        "To: me@example.test\r\nFrom: Ada <ada@example.test>\r\nMIME-Version: 1.0\r\n\
         {headers}\r\n\r\n{body}\r\n"
    );
    deliver(store, uidl, &raw).await;
}

fn html(subject: &str, id: &str) -> String {
    format!(
        "Subject: {subject}\r\nDate: {}\r\nMessage-ID: <{id}@example.test>\r\n\
         Content-Type: text/html; charset=utf-8",
        hours_ago(1)
    )
}

fn lines() -> String {
    ["One.", "Two.", "Three.", "Four.", "Five.", "Six."].join("\r\n")
}

async fn letters(store: &Store) {
    for (uidl, id, references) in [
        ("offsite0", "offsite0", ""),
        (
            "offsite1",
            "offsite1",
            "\r\nReferences: <offsite0@example.test>\r\nIn-Reply-To: <offsite0@example.test>",
        ),
    ] {
        let headers = format!(
            "Subject: {THREAD}\r\nDate: {}\r\nMessage-ID: <{id}@example.test>{references}",
            hours_ago(3)
        );
        letter(store, uidl, &headers, &lines()).await;
    }
    let headers = format!(
        "Subject: {OTHER}\r\nDate: {}\r\nMessage-ID: <lunch@example.test>",
        hours_ago(2)
    );
    letter(store, "lunch", &headers, "Noon?").await;
    let headers = format!(
        "Date: {}\r\nMessage-ID: <untitled@example.test>",
        hours_ago(2)
    );
    letter(store, "untitled", &headers, "No title.").await;
    letter(
        store,
        "wide",
        &html(WIDE, "wide"),
        "<table width=\"800\"><tr><td><table id=\"inner\" width=\"800\" \
         style=\"table-layout: fixed\"><tr><td>Wide words</td></tr></table></td></tr></table>",
    )
    .await;
    let cells: String = (1..=6)
        .map(|n| format!("<td style=\"white-space: nowrap\">Revenue of region {n}</td>"))
        .collect();
    let filler = "<p>More of it.</p>".repeat(60);
    letter(
        store,
        "table",
        &html(TABLE, "table"),
        &format!(
            "<p><a href=\"#part\">jump down</a></p><table><tr>{cells}<td id=\"last\">end</td></tr>\
             </table><img src=\"https://cdn.test/h.png\" alt=\"Hero\" width=\"200\" height=\"90\">\
             {filler}<h2 id=\"part\">The part</h2>{filler}"
        ),
    )
    .await;
    let headers = format!(
        "Subject: {PARTS}\r\nDate: {}\r\nMessage-ID: <parts@example.test>\r\n\
         Content-Type: multipart/mixed; boundary=\"m\"",
        hours_ago(1)
    );
    letter(
        store,
        "parts",
        &headers,
        &format!(
            "--m\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n\
             --r\r\nContent-Type: text/html\r\n\r\n<p>Look</p><img src=\"cid:dot@x\">\r\n\
             --r\r\nContent-Type: image/png; name=\"dot.png\"\r\nContent-ID: <dot@x>\r\n\
             Content-Disposition: inline\r\nContent-Transfer-Encoding: base64\r\n\r\n{PIXEL}\r\n\
             --r--\r\n\
             --m\r\nContent-Type: text/plain; name=\"notes.txt\"\r\n\
             Content-Disposition: attachment; filename=\"notes.txt\"\r\n\r\nNotes.\r\n--m--"
        ),
    )
    .await;
}

/// The height of the frame of the conversation's message `n`, from 1.
fn height(h: &Harness, n: usize) -> f32 {
    h.rect(&format!(
        ".reader-body article.frame:nth-of-type({n}) iframe.html"
    ))
    .map_or(0.0, |rect| rect.size.height.0)
}

#[test]
fn a_reply_is_read_where_it_arrives_and_a_conversation_left_folds_again() {
    crate::lane(async move {
        let mut window = Window::open(letters).await;
        window.open_subject(THREAD);
        window
            .until_stored("opening it reads it", async |client| {
                conversation(client.source(), THREAD).await.read == ReadState::Read
            })
            .await;

        let reply = format!(
            "To: me@example.test\r\nFrom: Ada <ada@example.test>\r\nSubject: Re: {THREAD}\r\n\
             Date: {}\r\nMessage-ID: <offsite2@example.test>\r\n\
             References: <offsite0@example.test> <offsite1@example.test>\r\n\
             In-Reply-To: <offsite1@example.test>\r\n\r\nAgreed.\r\n",
            hours_ago(0)
        );
        window.arrives("offsite2", &reply).await;
        window.until("the reply shows", |h| {
            h.count(".reader-body article.frame") == 3
        });
        // The one that was last is now an earlier one, as tall as what it holds.
        window.until("the earlier message stays whole", |h| height(h, 2) > 100.0);
        window
            .until_stored("the reply on screen is read", async |client| {
                conversation(client.source(), THREAD).await.read == ReadState::Read
            })
            .await;

        // The reply takes its conversation to the top, and every row under it moves: a click before
        // that lands on the row beside the one aimed at.
        window.until("its conversation is the newest", |h| {
            subjects_of(h).first().is_some_and(|first| first == THREAD)
        });
        window.open_subject(OTHER);
        window.open_subject(THREAD);
        window.until("read messages are folded again", |h| {
            h.count(".reader-body .fold-line") == 2
        });
    });
}

/// The width of the fixed table in the open message.
fn inner(h: &Harness) -> f32 {
    h.frame(FRAME)
        .and_then(|frame| frame.width("#inner"))
        .map_or(0.0, |px| px.0)
}

#[test]
fn a_page_s_fit_follows_the_pane_both_ways_however_long_it_has_been_open() {
    crate::lane(async move {
        let mut window = Window::open(letters).await;
        window.open_subject(WIDE);
        window.until("it is shrunk to the pane", |h| {
            let pane = h.rect(FRAME).map_or(0.0, |rect| rect.size.width.0);
            inner(h) > 0.0 && inner(h) <= pane && inner(h) < 799.0
        });
        // The message's box stands one step under the header (`--s-12`).
        let head = window.harness.rect(".reader-meta").expect("the header");
        let page = window
            .harness
            .rect(".reader-body article.frame:last-of-type .message-page")
            .expect("the message's box");
        let band = page.origin.y.0 - (head.origin.y.0 + head.size.height.0);
        assert!(
            (band - 12.0).abs() < 1.0,
            "a band of {band} px above the box"
        );

        window.harness.advance(ms(15_000));
        let opened = inner(&window.harness);

        window.harness.resize_window(Extent {
            width: 1100,
            height: 860,
        });
        window.until("narrower, it is shrunk further", |h| {
            let pane = h.rect(FRAME).map_or(0.0, |rect| rect.size.width.0);
            inner(h) < opened - 1.0 && inner(h) <= pane
        });

        window.harness.resize_window(Extent {
            width: 1900,
            height: 860,
        });
        window.until("wider, it grows back", |h| inner(h) > opened + 1.0);
    });
}

#[test]
fn a_wide_table_fits_a_missing_picture_keeps_its_place_and_a_fragment_link_is_followed() {
    crate::lane(async move {
        let mut window = Window::open(letters).await;
        // One with no subject is titled as its row says it.
        window.open_subject(copy::empty::NO_SUBJECT);
        window.open_subject(TABLE);
        window.until("the whole table is in the pane", |h| {
            let right = h
                .rect(FRAME)
                .map_or(0.0, |rect| rect.origin.x.0 + rect.size.width.0);
            h.frame(FRAME)
                .and_then(|frame| frame.centre("#last"))
                .is_some_and(|end| end.x.0 < right)
        });
        let frame = window.harness.frame(FRAME).expect("the frame");
        assert_eq!(frame.text_of(".mailo-missing").as_deref(), Some("Hero"));
        assert!(frame.width(".mailo-missing").is_some_and(|px| px.0 > 50.0));

        let link = frame.centre("a[href='#part']").expect("the link");
        window.harness.click(link);
        window.until("the part named is in view", |h| {
            let bottom = h
                .rect(FRAME)
                .map_or(0.0, |rect| rect.origin.y.0 + rect.size.height.0);
            h.frame(FRAME)
                .and_then(|frame| frame.centre("#part"))
                .is_some_and(|part| part.y.0 < bottom)
        });
        assert!(window.opened().is_empty(), "the browser was asked");
    });
}

#[test]
fn the_sender_s_card_and_a_preview_give_the_keyboard_back_to_what_opened_them() {
    crate::lane(async move {
        const NAME: &str = ".reader-meta .person-name";
        let mut window = Window::open(letters).await;
        window.open_subject(PARTS);
        window.until("the message is drawn", |h| h.count(NAME) == 1);
        // The picture in the text is not listed under it too.
        window.until("the file is listed", |h| h.count(".att-tile") == 1);

        window.click(NAME);
        window.until("the card opens", |h| h.count(".person-card") == 1);
        window.press(&[], Key::Escape, 1);
        window.until("Escape closes the card", |h| h.count(".person-card") == 0);
        assert_eq!(
            window.harness.count(".reader-body article.frame"),
            1,
            "Escape closed the message too"
        );
        window.until("the name has the keyboard", |h| h.is_focused(NAME));
        window.press(&[], Key::Enter, 1);
        window.until("Return presses it", |h| h.count(".person-card") == 1);
        window.press(&[], Key::Escape, 1);
        window.until("and it closes", |h| h.count(".person-card") == 0);

        // Edit Contact…'s popover keeps its words off its edges.
        let at = window.centre(NAME);
        window.harness.press(at, PointerButton::Secondary);
        window.menu_item(copy::menus::EDIT_CONTACT);
        window.until("the editor is inset", |h| {
            let edge = h.rect("[data-ask=contact]").map(|rect| rect.origin.x.0);
            let words = h
                .rect("[data-ask=contact] > *:first-child")
                .map(|rect| rect.origin.x.0);
            matches!((edge, words), (Some(edge), Some(words)) if words >= edge + 4.0)
        });
        window.press(&[], Key::Escape, 1);
        window.until("the editor closes", |h| h.count("[data-ask=contact]") == 0);

        let thumb = format!(
            ".att-tile [aria-label=\"{}\"]",
            copy::aria::preview("notes.txt")
        );
        window.click(&thumb);
        window.until("Peek opens", |h| h.count(".ds-peek") == 1);
        window.press(&[], Key::Escape, 1);
        window.until("the thumbnail has the keyboard", |h| {
            h.count(".ds-peek") == 0 && h.is_focused(&thumb)
        });
    });
}
