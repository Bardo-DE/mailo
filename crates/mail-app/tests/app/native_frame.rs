//! The Original view's guarantees on Blitz, against the reader's real frame
//! (`mail_ui::ui::native::OriginalFrame`, the `Sandbox` iframe in mailo's stylesheet) in a
//! headless Blitz document (`ui_blitz::Harness`).
//!
//! The webview's frame was held by its markup, and `crates/mail-ui/src/ui/reading/tests.rs` asserts that markup
//! (`sandbox=""`, no parent between the article and the iframe, the "sandboxed frame" note).
//! Blitz ignores `sandbox`; what holds the frame there is that it is a separate document, and
//! what it may reach is mailo's to say (`mail-ui`'s `ui/original`). So these assert the behaviour itself.
//! Each body here is fed *around* the sanitizer, as a parser differential or an ammonia miss
//! would deliver it: the guarantee must hold for markup the sanitizer should never have let
//! through. The same guarantees in the real window, through the sanitizer, are
//! `tests/app/native_original.rs`.
//!
//! The pairs, the webview's markup (gone with the webview) ↔ Blitz:
//! - `sandbox=""` without `allow-same-origin`, the frame being its own document, and without
//!   `allow-scripts` ↔ `the_frame_and_the_window_share_no_nodes_styles_or_scripts`, and
//!   `native_original.rs`'s check that no JS engine is built in;
//! - the sanitizer's blocked `src` ↔ `a_frame_fetches_nothing_without_consent_and_is_never_served_a_file`;
//! - `sandbox=""` without `allow-popups`/`allow-top-navigation` ↔
//!   `a_link_click_never_navigates_the_frame`.

use crate::drive;
use dioxus::prelude::*;
use drive::Drive;
use mail_ui::ui::native::OriginalFrame;
use mail_ui_kit::original::{Browse, Fetch, Original};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use ui_harness::{Clock, Harness, HarnessConfig, Viewport};

const VIEW: Viewport = Viewport {
    width: 800,
    height: 600,
    scale_percent: 100,
};

/// What the test window draws: the sender's markup, and the window's own extra CSS.
#[derive(Clone)]
struct Page {
    body: String,
    css: String,
}

/// A window with one element of its own beside the reader's Original frame.
#[component]
fn Window() -> Element {
    let page = use_context::<Page>();
    rsx! {
        style { {page.css} }
        div { class: "window",
            p { class: "b b-note ours", span { class: "probe", "MMMM" } }
            span { class: "tok-app", style: "display: inline-block", "x" }
            OriginalFrame { html: page.body }
        }
    }
}

/// A 7 × 5 PNG: an image that loads lays out 7 px wide, one that does not, 0.
fn swatch() -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(7, 5, image::Rgba([0, 160, 0, 255]))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("encode the swatch");
    bytes
}

/// Every URL fetched, answered with [`swatch`] at once.
#[derive(Default)]
struct Fetched(Mutex<Vec<String>>);

impl Fetch for Fetched {
    fn get(&self, url: String, done: Box<dyn FnOnce(Vec<u8>) + Send>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(url);
        done(swatch());
    }
}

impl Fetched {
    fn urls(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Every link opened.
#[derive(Default)]
struct Opened(Mutex<Vec<String>>);

impl Browse for Opened {
    fn open(&self, url: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(url.to_owned());
    }
}

impl Opened {
    fn urls(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// mailo's `Original`, with recorders for its fetches and its browser.
struct Held(Original, Arc<Fetched>, Arc<Opened>);

impl Held {
    fn new() -> Held {
        let fetched = Arc::new(Fetched::default());
        let opened = Arc::new(Opened::default());
        Held(
            Original::new(fetched.clone(), opened.clone()),
            fetched,
            opened,
        )
    }

    fn config(&self, page: Page) -> HarnessConfig {
        HarnessConfig::new(VIEW)
            .with_clock(Clock::Virtual)
            .with_context(page)
            .with_net(self.0.net())
            .with_frame_links(self.0.links())
            .with_contexts(self.0.contexts())
    }
}

fn open(held: &Held, body: &str, css: &str) -> Harness {
    let page = Page {
        body: body.to_owned(),
        css: css.to_owned(),
    };
    let mut harness = Harness::new(Window, held.config(page));
    harness.advance(Duration::from_millis(50));
    harness
}

const FRAME: &str = "iframe.html";

fn width(harness: &Harness, selector: &str) -> f32 {
    harness
        .rect(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn:\n{}", harness.html()))
        .size
        .width
        .0
}

fn frame_width(harness: &Harness, selector: &str) -> f32 {
    let frame = harness.frame(FRAME).expect("the frame has a document");
    frame
        .width(selector)
        .unwrap_or_else(|| panic!("{selector} is not in the frame:\n{}", frame.html()))
        .0
}

/// No same-origin: the window's queries never see the frame's nodes, and the frame's never see
/// the window's; a class the sender copies from mailo's markup finds only its own element. A
/// `<style>` resurrected in the frame, aimed at every element and at mailo's classes, leaves the
/// window's elements as they were; mailo's CSS and its custom properties (the way every the UI kit
/// token is spelled) do not reach the frame, however hard its rules insist. A `<script>` is
/// inert text.
#[test]
fn the_frame_and_the_window_share_no_nodes_styles_or_scripts() {
    let held = Held::new();
    let body = "<p class='b b-note theirs'>from the sender</p><div class='reader-body'></div>";
    let harness = open(&held, body, "");
    let frame = harness.frame(FRAME).expect("the frame has a document");
    assert_eq!(harness.count(".b-note"), 1, "the window saw into the frame");
    assert_eq!(harness.count(".theirs"), 0);
    assert_eq!(frame.count(".b-note"), 1);
    assert_eq!(
        frame.count(".ours, .probe, .tok-app"),
        0,
        "the frame saw the window"
    );
    assert_eq!(frame.count(".reader-body"), 1, "its own copy, not ours");
    assert!(!frame.text().contains("MMMM"));
    let ours = harness.text_of(".window > .b-note").unwrap_or_default();
    assert!(!ours.contains("from the sender"), "{ours}");

    let hostile = "<style>* { font-size: 64px !important; letter-spacing: 30px !important; \
        padding: 0 50px !important } .probe, .b-note, span { display: none !important }</style>\
        <p>hi</p>";
    let plain = width(&open(&held, "<p>hi</p>", ""), ".probe");
    let attacked = open(&held, hostile, "");
    assert!(plain > 0.0, "the probe is not drawn");
    assert_eq!(
        width(&attacked, ".probe"),
        plain,
        "the sender's CSS reached the window"
    );
    assert_eq!(attacked.count(".probe"), 1);

    let body = "<span class='probe' style='display: inline-block'>MMMM</span>\
        <span class='tok' style='display: inline-block; padding-left: var(--probe-pad)'>x</span>\
        <span class='bare' style='display: inline-block'>x</span>";
    let loud = ":root, html, body, * { --probe-pad: 40px } \
        span, .probe { font-size: 64px !important; padding: 0 40px !important } \
        .tok-app { padding-left: var(--probe-pad) }";
    let quiet = open(&held, body, "");
    let shouted = open(&held, body, loud);
    assert_eq!(
        frame_width(&shouted, ".probe"),
        frame_width(&quiet, ".probe"),
        "the window's CSS reached the frame"
    );
    // The token resolves in the window and not in the frame.
    assert!(
        width(&shouted, ".tok-app") > width(&quiet, ".tok-app") + 30.0,
        "the token did not resolve in the window, so this proves nothing"
    );
    assert_eq!(
        frame_width(&shouted, ".tok"),
        frame_width(&shouted, ".bare"),
        "the window's custom property reached the frame"
    );

    let body = "<p class='inner'>hello</p>\
        <script>document.body.innerHTML = '<p class=\"pwned\">rewritten</p>'; \
        parent.document.body.innerHTML = '<p class=\"pwned\">rewritten</p>';</script>\
        <img src='data:image/png;base64,iVBORw0KGgo=' onerror=\"document.title='pwned'\">";
    let mut harness = open(&held, body, "");
    harness.advance(Duration::from_millis(200));
    let frame = harness.frame(FRAME).expect("the frame has a document");
    assert_eq!(frame.count(".pwned"), 0);
    assert_eq!(frame.count(".inner"), 1);
    assert_eq!(harness.count(".pwned"), 0);
    assert_eq!(harness.count(".probe"), 1);
}

/// Zero requests without consent: remote images in the frame's markup (which the sanitizer
/// would have stripped) are neither fetched nor shown, and the frame is never served `file:`.
/// (Nor with consent: a consented list is read through a web-only filter,
/// `mail-ui`'s `ui/original/consent_tests.rs`.)
#[test]
fn a_frame_fetches_nothing_without_consent_and_is_never_served_a_file() {
    let held = Held::new();
    let body = "<img class='remote' src='https://tracker.example.test/pixel.png'>\
        <img class='plain' src='http://cdn.example.test/a.png'>";
    let harness = open(&held, body, "");
    assert_eq!(frame_width(&harness, ".remote"), 0.0);
    assert_eq!(frame_width(&harness, ".plain"), 0.0);

    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("on-disk.png");
    std::fs::write(&path, swatch()).expect("write the swatch");
    let body = format!("<img class='disk' src='file://{}'>", path.display());
    let harness = open(&held, &body, "");
    assert_eq!(
        frame_width(&harness, ".disk"),
        0.0,
        "the frame read the disk"
    );
    assert_eq!(held.1.urls(), Vec::<String>::new());
}

/// No navigation: a link clicked in the frame reloads nothing and fetches nothing. The click is
/// heard and handed to the browser, checked: a `file:` or `javascript:` link opens nothing.
#[test]
fn a_link_click_never_navigates_the_frame() {
    let body = "<body style='margin:0'>\
        <a class='web' href='https://shop.example.test/offer' style='display:block; font-size:40px'>Offer</a>\
        <a class='disk' href='file:///etc/passwd' style='display:block; font-size:40px'>Disk</a>\
        <a class='js' href='javascript:alert(1)' style='display:block; font-size:40px'>Script</a>\
        </body>";
    let held = Held::new();
    let mut harness = open(&held, body, "");
    let before = harness.frame(FRAME).expect("a frame document").id();
    for link in ["a.web", "a.disk", "a.js"] {
        let at = harness
            .frame(FRAME)
            .and_then(|frame| frame.centre(link))
            .unwrap_or_else(|| panic!("{link} is not drawn"));
        harness.click(at);
        harness.advance(Duration::from_millis(50));
    }
    let after = harness.frame(FRAME).expect("still a frame document");
    assert_eq!(after.id(), before, "the frame navigated");
    assert_eq!(after.text_of("a.web").as_deref(), Some("Offer"));
    assert_eq!(held.1.urls(), Vec::<String>::new());
    assert_eq!(
        held.2.urls(),
        vec!["https://shop.example.test/offer".to_owned()]
    );
}

/// A newsletter's mobile sheet sets its content cells to `display: block` under a narrow
/// viewport (the Beefree/MoEngage builders' `.stack .column`): the cell and what it holds still
/// lay out, as a browser's anonymous cell does, rather than at nothing.
#[test]
fn a_block_table_cell_in_a_narrow_frame_still_lays_out_its_text() {
    let held = Held::new();
    let body = "<style>@media (max-width: 590px) { .stack .column { width: 100% !important; \
        display: block } }</style>\
        <table width='100%'><tr><td><table class='row-content stack' width='570' \
        style='width: 570px; margin: 0 auto'><tr><td class='column' width='100%'>\
        <p class='copy'>Last chance to shop selected styles</p>\
        <span class='cta'>Shop Now</span></td></tr></table></td></tr></table>";
    let page = Page {
        body: body.to_owned(),
        css: String::new(),
    };
    let narrow = Viewport {
        width: 500,
        height: 600,
        scale_percent: 100,
    };
    let mut harness = Harness::new(
        Window,
        HarnessConfig::new(narrow)
            .with_clock(Clock::Virtual)
            .with_context(page)
            .with_net(held.0.net())
            .with_frame_links(held.0.links())
            .with_contexts(held.0.contexts()),
    );
    harness.advance(Duration::from_millis(50));
    assert!(
        frame_width(&harness, ".copy") > 0.0,
        "the text has no width"
    );
    assert!(
        frame_width(&harness, ".cta") > 0.0,
        "the button has no width"
    );
}

/// A frame's whole document as the reader builds it (`mail_logic::reader`'s `frame_document`): the base
/// sheet's rules that bear on width, then the sender's markup in the inset, in a `<body>` carrying
/// `body_style`, the sender's own `<body>` style the sanitizer moves onto the frame's.
fn document(body_style: &str, markup: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>html, body {{ margin: 0; }} \
         body {{ padding: 0; font: 14px sans-serif; background: #fff; }} \
         img {{ max-width: max(100%, 64px); }} table {{ max-width: 100%; }}</style></head>\
         <body style=\"{body_style}\"><div class=\"mailo-inset\" style=\"display:block!important;\
         box-sizing:border-box!important;width:auto!important;max-width:none!important;\
         min-width:0!important;float:none!important;position:static!important;margin:0!important;\
         border:0!important;padding:18px!important\">{markup}</div></body></html>"
    )
}

/// `html` in a window `width` wide, once the frame has been measured and drawn again.
fn drawn(html: &str, width: u32) -> Harness {
    let held = Held::new();
    let page = Page {
        body: html.to_owned(),
        css: String::new(),
    };
    let view = Viewport {
        width,
        height: 800,
        scale_percent: 100,
    };
    let mut harness = Harness::new(
        Window,
        HarnessConfig::new(view)
            .with_clock(Clock::Virtual)
            .with_context(page)
            .with_net(held.0.net())
            .with_frame_links(held.0.links())
            .with_contexts(held.0.contexts()),
    );
    for _ in 0..8 {
        harness.advance(Duration::from_millis(150));
    }
    harness
}

/// A notification's shape (a Facebook one's): a table of 100% around a table around a `td
/// width="960"`, a stray `<body style="max-width: 480px; margin: 0 auto">` in that cell (the
/// sanitizer moves its style onto the frame's own body), and the message itself, a table at most
/// 480 px wide and centred, under it. A browser sizes the auto-width tables to what they hold, at
/// most the room they have, so the message is 480 px: the cell's 960 is a wish. It is drawn at
/// the text size, centred in the frame, not shrunk to fit a 960 px page and a centring margin.
const NOTICE: &str = "<style>@media all and (max-width: 480px) { .row { width: 100% } }</style>\
    <table width='100%'><tr><td width='100%' align='center'><table align='center'><tr>\
    <td width='960' align='center'>\
    <table id='message' align='center' style='border-collapse: collapse; max-width: 480px; \
    margin: 0 auto'><tr><td><div class='copy' style='width: 440px'>A person you may know\
    </div></td></tr></table></td></tr></table></td></tr></table>";

#[test]
fn a_message_in_a_wide_cell_is_drawn_at_the_text_size_not_shrunk_to_the_cell() {
    let page = document("max-width: 480px; margin: 0 auto", NOTICE);
    for window in [700_u32, 900] {
        let harness = drawn(&page, window);
        // At the text size the message is the 440 px it is laid out at (the body's 480 less the
        // inset's two 18 px); shrunk to fit a 960 px cell it would be 0.4 to 0.7 of that.
        let message = frame_width(&harness, ".copy");
        assert!(
            (message - 440.0).abs() < 1.0,
            "{window} px window: the message is {message} px, not its own 440"
        );
        let frame = harness.frame(FRAME).expect("the frame has a document");
        let middle = frame.centre("#message").expect("the message is drawn").x.0;
        let frame_middle = width(&harness, FRAME) / 2.0;
        assert!(
            (middle - frame_middle).abs() < 10.0,
            "{window} px window: the message is centred at {middle}, the frame at {frame_middle}"
        );
    }
}

/// A newsletter laid out for 800 px, its table and its picture fixed at that width, is still
/// drawn smaller to fit a narrower pane (Mail's way, rather than cut at the right edge).
#[test]
fn a_newsletter_fixed_wider_than_the_frame_is_still_shrunk_to_fit() {
    let markup = "<table width='100%'><tr><td align='center'>\
        <table width='800' style='width: 800px'><tr><td width='800'>\
        <div class='copy' style='width: 800px'>Fixed at 800</div></td></tr></table></td></tr></table>";
    let page = document("", markup);
    let harness = drawn(&page, 700);
    let copy = frame_width(&harness, ".copy");
    // 700 over the 800 and the inset's two 18 px: about 0.84 of 800.
    assert!(
        (600.0..700.0).contains(&copy),
        "the 800 px newsletter is {copy} px in a 700 px pane"
    );
    // Shrunk where it stood: the frame was not given a new document to parse and lay out again.
    let srcdoc = harness.attr(FRAME, "srcdoc").expect("the frame's document");
    assert!(!srcdoc.contains("zoom"), "the zoom was a new document");

    // Opened again, it starts at the fit it came to, and is laid out once.
    drop(harness);
    let again = drawn(&page, 700);
    let srcdoc = again.attr(FRAME, "srcdoc").expect("the frame's document");
    assert!(srcdoc.contains("zoom"), "opened again at its own size");
    let copy_again = frame_width(&again, ".copy");
    assert!(
        (copy_again - copy).abs() < 1.0,
        "opened again it is {copy_again} px, not the {copy} px it was fitted to"
    );
}

/// A fit kept from a narrow pane is not a wider one's: there the page opened again comes back
/// to its own size.
#[test]
fn a_fit_kept_in_a_narrow_pane_is_fitted_again_in_a_wider_one() {
    let markup = "<table width='800' style='width: 800px'><tr><td>\
        <div class='copy' style='width: 800px'>Fixed at 800</div></td></tr></table>";
    let page = document("", markup);
    let narrow = frame_width(&drawn(&page, 700), ".copy");
    assert!(narrow < 700.0, "not shrunk in the narrow pane: {narrow}");
    let wide = drawn(&page, 1100);
    let copy = frame_width(&wide, ".copy");
    assert!(
        (copy - 800.0).abs() < 1.0,
        "in a 1100 px pane the 800 px page is {copy} px"
    );
}
