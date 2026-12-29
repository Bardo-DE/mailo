//! Attachment previews in the real window: a stored picture's and a stored PDF's thumbnails in
//! the reader's strip, Peek, which they open (Esc closes it, the left and right arrows move
//! between the message's attachments, the up and down arrows turn a PDF's pages, Save stays, and
//! Space on a tile that has the keyboard opens it as a click does), no preview and no request for
//! a part still on the server, and a note instead of a decode for a picture that claims too many
//! pixels.
//!
//! The window is `mail_ui::ui::native::root` over a store seeded in a `TempDir`, and every
//! request its documents make beyond inline `data:` goes to a recorder that refuses it.

use base64::Engine as _;
use ui_blitz::{AppNet, NetDecision, NetPolicy, NetReply, NetRequest};
use ui_components::prelude::ShortcutKey as Key;
use ui_harness::{Clock, Harness, HarnessConfig, Viewport};

use crate::settle;
use settle::settle_until;

use crate::drive;
use drive::Drive;
use mail_core::Store;
use mail_core::client::{Client, ClientConfig};
use mail_core::fixtures::absorb_rebuilt_into;
use mail_core::{Arrival, Destination, absorb};
use mail_domain::*;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) use crate::store::acct_account;

pub(super) const VIEW: Viewport = Viewport {
    width: 1280,
    height: 900,
    scale_percent: 100,
};

/// Two pages: 200 × 100 points, then 200 × 300.
pub(super) const TWO_PAGES: &[u8] =
    include_bytes!("../../../mail-core/tests/fixtures/two-pages.pdf");

/// Every request a document made that was not inline, refused.
#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl AppNet for Recorder {
    fn decide(&self, request: &NetRequest) -> NetDecision {
        self.0.lock().unwrap().push(request.url().to_owned());
        NetDecision::Deny
    }

    fn fetch(&self, _request: NetRequest, _reply: NetReply) {}
}

pub(super) fn png(width: u32, height: u32) -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(width, height, image::Rgb([30, 120, 200]));
    let mut out = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// A PNG whose header claims 100 000 × 100 000 pixels: 30 GB decoded, a few dozen bytes sent.
fn bomb() -> Vec<u8> {
    let mut png = png(1, 1);
    png[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    png[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A message carrying `parts`: `(declared type, name, bytes)`.
pub(super) fn carrying(
    subject: &str,
    id: &str,
    date: &str,
    parts: &[(&str, &str, &[u8])],
) -> String {
    let mut raw = format!(
        "From: ada@example.test\r\nTo: me@example.test\r\nSubject: {subject}\r\nDate: {date}\r\n\
         Message-ID: <{id}@example.test>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
         --mix\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nAttached.\r\n"
    );
    for (mime, name, bytes) in parts {
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        let lines: Vec<&str> = encoded
            .as_bytes()
            .chunks(76)
            .map(|line| std::str::from_utf8(line).unwrap())
            .collect();
        raw.push_str(&format!(
            "--mix\r\nContent-Type: {mime}; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            lines.join("\r\n")
        ));
    }
    raw.push_str("--mix--\r\n");
    raw
}

/// A large IMAP message as the store holds it: its photo left on the server (`reconstruct`).
fn rebuilt(date: &str) -> String {
    format!(
        "From: ada@example.test\r\nTo: me@example.test\r\nSubject: The big photo\r\nDate: {date}\r\n\
         Message-ID: <big@example.test>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
         --mix\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nToo big to send whole.\r\n\
         --mix\r\nContent-Type: image/png; name=\"big.png\"\r\n\
         Content-Disposition: attachment; filename=\"big.png\"\r\n\
         Content-Transfer-Encoding: base64\r\nX-Mailo-Remote-Section: 2\r\n\
         X-Mailo-Remote-Octets: 9000000\r\n\r\n\r\n--mix--\r\n"
    )
}

/// An empty store under `dir` with the test account and its identity, `me@example.test`.
pub(super) async fn with_account(dir: &std::path::Path) -> Store {
    let store = Store::open(&dir.join("mail.db")).await.unwrap();
    mail_core::fixtures::seed::add(&store, &acct_account(), "me@example.test").await;
    mail_core::fixtures::seed::add_identity(
        &store,
        &acct_account(),
        "me@example.test",
        IsDefault::Default,
    )
    .await;
    store
}

/// Newest first: the photo and the report; the bomb and an SVG; the photo left on the server.
async fn seeded(dir: &std::path::Path) -> Arc<Store> {
    let store = with_account(dir).await;
    let now = jiff::Timestamp::now();
    let date = |hours: i64| {
        jiff::fmt::rfc2822::to_string(
            &(now - jiff::SignedDuration::from_hours(hours)).to_zoned(jiff::tz::TimeZone::UTC),
        )
        .expect("a date")
    };
    let inbox = MailboxRef {
        account: acct_account(),
        path: "INBOX".to_owned(),
    };
    let arrival = |uidl: &str, raw: String| Arrival {
        remote: RemoteRef::Pop {
            uidl: uidl.to_owned(),
        },
        raw: raw.into_bytes(),
    };
    let photo = png(400, 200);
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><image href=\"https://tracker.example.test/p.png\"/></svg>";
    absorb(
        &store,
        acct_account(),
        inbox.clone(),
        Some(SyncCursor::Pop),
        vec![
            arrival(
                "photo",
                carrying(
                    "Holiday",
                    "holiday",
                    &date(1),
                    &[
                        ("image/png", "beach.png", &photo),
                        ("application/pdf", "report.pdf", TWO_PAGES),
                    ],
                ),
            ),
            arrival(
                "bomb",
                carrying(
                    "Scans",
                    "scans",
                    &date(2),
                    &[
                        ("image/png", "huge.png", &bomb()),
                        ("image/svg+xml", "logo.svg", svg),
                    ],
                ),
            ),
        ],
        false,
        now,
    )
    .await
    .unwrap();
    absorb_rebuilt_into(
        &store,
        acct_account(),
        Destination {
            mailbox: inbox,
            role: MailboxRole::Inbox,
            came: mail_core::Came::Kept,
        },
        vec![arrival("big", rebuilt(&date(3)))],
        now,
    )
    .await
    .unwrap();
    Arc::new(store)
}

struct Window {
    harness: Harness,
    client: Client,
    asked: Arc<Recorder>,
    _dir: tempfile::TempDir,
}

pub(super) fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

async fn open() -> Window {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::open(
        seeded(dir.path()).await,
        ClientConfig::new(tokio::runtime::Handle::current()),
    );
    let contexts = mail_ui::ui::native::contexts(
        client.clone(),
        None,
        None,
        mail_ui_model::ask::Open::raise(),
    );
    let asked = Arc::new(Recorder::default());
    let config = HarnessConfig::new(VIEW)
        .with_net(NetPolicy::Custom(asked.clone()))
        .with_clock(Clock::Virtual)
        .with_contexts(contexts);
    let mut harness = Harness::new(mail_ui::ui::native::root, config);
    harness.advance(ms(300));
    settle_until(&mut harness, |h| h.count(".list .ds-thread") > 0);
    Window {
        harness,
        client,
        asked,
        _dir: dir,
    }
}

pub(super) fn open_row(harness: &mut Harness, n: usize) {
    let subject = format!(".list .ds-list-item[aria-posinset=\"{n}\"] .ds-row .ds-thread-sub");
    let rect = harness
        .rect(&subject)
        .unwrap_or_else(|| panic!("{subject} is not drawn:\n{}", harness.html()));
    harness.click(ui_components::prelude::Point {
        x: ui_components::prelude::Px(rect.origin.x.0 + 24.0),
        y: ui_components::prelude::Px(rect.origin.y.0 + rect.size.height.0 / 2.0),
    });
    harness.advance(ms(300));
}

pub(super) fn click(harness: &mut Harness, selector: &str) {
    let at = harness
        .centre(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn:\n{}", harness.html()));
    harness.click(at);
    harness.advance(ms(100));
}

/// The strip's `n`th tile (1-based).
pub(super) fn item(n: usize) -> String {
    format!(".attachments .att-strip > .att-tile:nth-child({n})")
}

/// the UI kit's Peek, the one preview.
pub(super) const PEEK: &str = ".ds-peek";
const PICTURE: &str = ".ds-peek .peek-picture";
const PAGE: &str = ".ds-peek .peek-page";

/// Peek's head button that says or is named `label`.
fn head_button(harness: &Harness, label: &str) -> String {
    (1..=6)
        .map(|n| format!(".peek-head .ds-button:nth-of-type({n})"))
        .find(|selector| {
            harness.text_of(selector).as_deref() == Some(label)
                || harness.attr(selector, "aria-label").as_deref() == Some(label)
        })
        .unwrap_or_else(|| panic!("no {label} in Peek's head:\n{}", harness.html()))
}

/// A stored PNG leads its row with a thumbnail drawn from its bytes, and a press opens Peek on
/// it, larger, with Save; Esc closes Peek and leaves the conversation open. A stored PDF in the
/// same conversation leads its row with the UI kit's first-page thumbnail; Peek shows its pages one at
/// a time, the up and down arrows turn them, and they stop at the last.
#[test]
fn a_stored_picture_and_pdf_show_thumbnails_that_open_peek() {
    crate::lane(async move {
        let mut window = open().await;
        let harness = &mut window.harness;
        open_row(harness, 1);
        let thumb = format!("{} .att-thumb img", item(1));
        settle_until(harness, |h| h.count(&thumb) == 1);
        let src = harness.attr(&thumb, "src").unwrap();
        assert!(
            src.starts_with("data:image/png;base64,"),
            "the picture's thumbnail: {src}"
        );
        let rect = harness.rect(&thumb).unwrap();
        // 400 × 200 fitted into 32 × 32 at its own aspect.
        assert!(
            (rect.size.width.0 - 32.0).abs() < 1.0 && (rect.size.height.0 - 16.0).abs() < 1.0,
            "the thumbnail is drawn at {:?}",
            rect.size
        );
        assert_eq!(harness.count(PEEK), 0, "Peek was open unasked");

        click(harness, &format!("{} .att-thumb", item(1)));
        settle_until(harness, |h| h.count(PICTURE) == 1);
        assert_eq!(
            harness.attr(PEEK, "aria-label").as_deref(),
            Some("beach.png"),
            "the picture's Peek"
        );
        let big = harness.attr(PICTURE, "src").unwrap();
        assert!(
            big.starts_with("data:image/png;base64,"),
            "the picture's Peek: {big}"
        );
        assert_ne!(big, src, "Peek drew the thumbnail, not the picture");
        let drawn = harness.rect(PICTURE).unwrap();
        assert!(
            drawn.size.width.0 > 56.0,
            "Peek's picture is no larger than the thumbnail: {:?}",
            drawn.size
        );
        head_button(harness, mail_ui_model::copy::controls::SAVE);
        assert_eq!(harness.count(PAGE), 0, "a picture was given pages");

        harness.key(Key::Escape);
        settle_until(harness, |h| h.count(PEEK) == 0);
        assert_eq!(
            harness.count(&thumb),
            1,
            "Esc closed the conversation along with Peek"
        );
        assert!(
            window.asked.0.lock().unwrap().is_empty(),
            "the picture: the window asked the network for {:?}",
            window.asked.0.lock().unwrap()
        );

        // The PDF, in the same conversation.
        let thumb = format!("{} .att-thumb .ds-pdf-thumb", item(2));
        settle_until(harness, |h| {
            h.attr(&thumb, "data-state").as_deref() == Some("ready")
        });
        assert_eq!(
            harness.attr(&thumb, "aria-label").as_deref(),
            Some("report.pdf"),
            "the PDF's thumbnail"
        );

        click(harness, &format!("{} .att-thumb", item(2)));
        settle_until(harness, |h| {
            h.text_of(PAGE).as_deref() == Some("Page 1 of 2")
        });
        let first = harness.attr(PICTURE, "src").unwrap();
        // The first page is 2:1, the second 2:3.
        let shape = |h: &Harness| {
            let r = h.rect(PICTURE).unwrap();
            r.size.width.0 / r.size.height.0
        };
        assert!(
            (shape(harness) - 2.0).abs() < 0.05,
            "the first page's shape: {}",
            shape(harness)
        );

        harness.key(Key::Down);
        settle_until(harness, |h| {
            h.text_of(PAGE).as_deref() == Some("Page 2 of 2")
                && h.attr(PICTURE, "src").as_deref() != Some(first.as_str())
        });
        assert!(
            (shape(harness) - 2.0 / 3.0).abs() < 0.05,
            "the second page's shape: {}",
            shape(harness)
        );
        let second = harness.attr(PICTURE, "src").unwrap();

        harness.key(Key::Down);
        harness.advance(ms(300));
        assert_eq!(
            harness.text_of(PAGE).as_deref(),
            Some("Page 2 of 2"),
            "the down arrow turned past the last page"
        );
        assert_eq!(
            harness.attr(PICTURE, "src").unwrap(),
            second,
            "the down arrow turned past the last page"
        );

        harness.key(Key::Up);
        settle_until(harness, |h| {
            h.text_of(PAGE).as_deref() == Some("Page 1 of 2")
                && h.attr(PICTURE, "src").as_deref() == Some(first.as_str())
        });
        let next = head_button(harness, mail_ui_model::copy::aria::NEXT_PAGE);
        click(harness, &next);
        settle_until(harness, |h| {
            h.text_of(PAGE).as_deref() == Some("Page 2 of 2")
        });
        head_button(harness, mail_ui_model::copy::controls::SAVE);

        harness.key(Key::Escape);
        settle_until(harness, |h| h.count(PEEK) == 0);
        assert!(
            window.asked.0.lock().unwrap().is_empty(),
            "the PDF: the window asked the network for {:?}",
            window.asked.0.lock().unwrap()
        );
    });
}

/// A picture still on the server shows no preview, and drawing its row fetched nothing: the part
/// is still on the server and the window asked the network for nothing. A picture whose header
/// claims 100 000 × 100 000 pixels is refused with a note and never decoded; an SVG is a file,
/// not a picture.
#[test]
fn a_remote_part_an_oversized_picture_and_an_svg_draw_no_preview() {
    crate::lane(async move {
        let mut window = open().await;
        let remote = window
            .client
            .stored()
            .offline(acct_account())
            .await
            .unwrap()
            .parts_remote;
        assert_eq!(remote, 1, "the fixture's photo is not on the server");
        let harness = &mut window.harness;

        // The part still on the server.
        open_row(harness, 3);
        settle_until(harness, |h| h.count(".attachments .att-tile") == 1);
        harness.advance(ms(600));
        assert_eq!(
            harness.count(".attachments .att-thumb"),
            0,
            "the remote part has a thumbnail"
        );
        assert_eq!(
            harness.count(".attachments .att-note"),
            0,
            "the remote part has a note"
        );
        assert_eq!(
            harness
                .attr(&format!("{} > .ds-button", item(1)), "aria-label")
                .as_deref(),
            Some("Download big.png"),
            "what the remote part's button does"
        );
        assert_eq!(
            window
                .client
                .stored()
                .offline(acct_account())
                .await
                .unwrap()
                .parts_remote,
            remote,
            "drawing the row fetched the part"
        );

        // The oversized picture and the SVG.
        open_row(harness, 2);
        let note = format!("{} .att-note", item(1));
        settle_until(harness, |h| h.count(&note) == 1);
        assert_eq!(
            harness.text_of(&note).as_deref(),
            Some("Too large to preview (100000 × 100000)"),
            "the oversized picture's note"
        );
        assert_eq!(
            harness.count(".attachments .att-thumb"),
            0,
            "the oversized picture was drawn"
        );
        harness.advance(ms(300));
        assert_eq!(
            harness.count(&format!("{} .att-thumb", item(2))),
            0,
            "the SVG was drawn"
        );
        assert_eq!(
            harness.count(&format!("{} .att-note", item(2))),
            0,
            "the SVG has a note"
        );
        assert!(
            window.asked.0.lock().unwrap().is_empty(),
            "the window asked the network for {:?}",
            window.asked.0.lock().unwrap()
        );
    });
}
