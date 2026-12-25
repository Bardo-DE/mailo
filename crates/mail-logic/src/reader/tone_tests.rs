use super::*;
use crate::reader::{FrameBody, FrameWords, Prefer, SanitizePolicy, frame_of, sanitize};
use proptest::prelude::*;

fn contrast(ink: [u8; 3], ground: [u8; 3]) -> f32 {
    let (a, b) = (luminance(ink), luminance(ground));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn rgb(hex: &str) -> [u8; 3] {
    parsed(hex).expect("a colour").0
}

/// The dark value of `property` in the declarations `style`.
fn dark(style: &str, property: &str) -> [u8; 3] {
    let edit = Edit {
        recolour: true,
        scheme: Tone::Light,
    };
    let (out, _) = walked(style, Context::Declarations, edit);
    let value = out
        .split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .find(|(name, _)| name.trim() == property)
        .unwrap_or_else(|| panic!("no {property} in {out}"))
        .1;
    rgb(value.trim())
}

/// The frame of the HTML message `body`, and how it can be drawn.
fn framed(body: &str) -> (String, Drawing) {
    let raw = format!("Content-Type: text/html\r\n\r\n{body}");
    let parsed = mail_domain::mime::parse(raw.as_bytes()).expect("a message");
    let drawing = drawing_of(parsed.html.as_deref().expect("html"));
    let safe =
        sanitize(parsed.html.as_deref().expect("html"), SanitizePolicy::FRAME).expect("sanitized");
    let page = format!(
        "<html><head><style {PAGE_SHEET}>body{{color:#202020;background:#ffffff}}</style></head>\
         <body>{}</body></html>",
        safe.as_str()
    );
    (page, drawing)
}

/// Small messages, the ink and ground their words end on, and the contrast between them. The
/// colours are what the declarations of the element the words are in come to.
#[test]
fn each_kind_of_message_is_readable_in_the_dark() {
    // (case, the declarations the words are under, how it is drawn)
    let cases = [
        (
            "personal mail",
            "color:#202020;background:#ffffff",
            Drawing::Adapted,
        ),
        (
            "a newsletter's cell",
            "color:rgb(51, 51, 51);background-color:#f4efe6",
            Drawing::Adapted,
        ),
        (
            "a brand button",
            "color:#fff;background:#0066cc",
            Drawing::Adapted,
        ),
        (
            "white on white",
            "color:white;background-color:white",
            Drawing::Adapted,
        ),
        (
            "hsl on named",
            "color:hsl(0 100% 30%);background:beige",
            Drawing::Adapted,
        ),
        (
            "a dark header",
            "color:#eeeeee;background:#111111",
            Drawing::Adapted,
        ),
    ];
    for (case, style, drawing) in cases {
        let body = format!("<table><tr><td style=\"{style}\">Hi</td></tr></table>");
        assert_eq!(drawing_of(&body), drawing, "{case}");
        let background = if style.contains("background-color") {
            "background-color"
        } else {
            "background"
        };
        let (ink, ground) = (dark(style, "color"), dark(style, background));
        assert!(
            contrast(ink, ground) >= CONTRAST,
            "{case}: {ink:?} on {ground:?} is {}",
            contrast(ink, ground)
        );
    }
    // The page a message with no colours takes is the window's.
    assert_eq!(dark("background:#ffffff", "background"), PAGE);
    // A brand colour keeps its hue, and a dark ground stays as it was.
    let [r, _, b] = dark("background:#0066cc", "background");
    assert!(b > r, "still blue");
    assert_eq!(dark("background:#111111", "background"), rgb("#111111"));
}

#[test]
fn what_cannot_be_recoloured_stays_light_and_dark_aware_mail_keeps_its_own_rules() {
    let cases = [
        (
            "<td background=\"https://x.test/a.png\">Hi</td>",
            Drawing::Light,
        ),
        (
            "<div style=\"background:url(cid:a) white\">Hi</div>",
            Drawing::Light,
        ),
        (
            "<style>td{background-image:linear-gradient(red,blue)}</style>",
            Drawing::Light,
        ),
        ("<div style=\"color:var(--ink)\">Hi</div>", Drawing::Light),
        ("<p style=\"margin:0\">Hi</p>", Drawing::Adapted),
        (
            "<meta name=\"color-scheme\" content=\"light dark\"><p>Hi</p>",
            Drawing::Adapted,
        ),
        (
            "<style>@media (prefers-color-scheme: dark){body{background:#000;color:#fff}}</style>\
             <body bgcolor=\"#ffffff\">Hi</body>",
            Drawing::Own,
        ),
        // A dark rule that only swaps a logo leaves a white page: recoloured instead.
        (
            "<style>@media (prefers-color-scheme: dark){.logo{display:none}}</style>\
             <body bgcolor=\"#ffffff\">Hi</body>",
            Drawing::Adapted,
        ),
    ];
    for (body, drawing) in cases {
        assert_eq!(drawing_of(body), drawing, "{body}");
    }
}

#[test]
fn a_toned_document_keeps_both_and_shows_one() {
    let (page, drawing) = framed(
        "<style>@media (prefers-color-scheme: dark){p{color:#fafafa}}</style>\
         <table bgcolor=\"ffffff\"><tr><td><font color=\"#000000\">Hi</font></td></tr></table>",
    );
    let light = toned(&page, drawing, Tone::Light);
    assert!(light.contains("data-mailo-tone=\"light\""), "{light}");
    assert!(
        light.contains("bgcolor=\"ffffff\""),
        "the sender's own: {light}"
    );
    assert!(light.contains("color=\"#000000\""), "{light}");
    assert!(
        light.contains("@media (min-width:999999999px){p{color:#fafafa}}"),
        "the dark rule is off in a light frame: {light}"
    );
    let dark = toned(&page, drawing, Tone::Dark);
    assert!(dark.contains("bgcolor=\"#2a2a2a\""), "{dark}");
    assert!(
        dark.contains("data-mailo-other-bgcolor=\"ffffff\""),
        "{dark}"
    );

    let own = toned(&page, Drawing::Own, Tone::Dark);
    assert!(
        own.contains("@media (min-width:0px){p{color:#fafafa}}"),
        "{own}"
    );
    assert!(own.contains("bgcolor=\"ffffff\""), "{own}");

    let kept = toned(&page, Drawing::Light, Tone::Dark);
    assert!(kept.contains("color:#202020;background:#ffffff"), "{kept}");
}

/// The frame as it is made, which is what is cached and what every other use starts from, holds
/// the sender's colours; so does what a reply or a printout reads.
#[test]
fn the_frame_and_what_is_quoted_keep_the_original_colours() {
    let html = "<p style=\"color:#d93025\">Hi</p>";
    let quoted = sanitize(html, SanitizePolicy::CURRENT).expect("sanitized");
    assert!(quoted.as_str().contains("color:#d93025"));
    let message = mail_domain::testing::message(1, "ada@example.test", "Hi", "Hi");
    let raw = format!("Content-Type: text/html\r\n\r\n{html}");
    let (frame, _) = frame_of(
        &message,
        SanitizePolicy::FRAME,
        Prefer::Html,
        &FrameWords::new("Show"),
        &|_| None,
        &|_| mail_domain::mime::parse(raw.as_bytes()).ok(),
    );
    let FrameBody::Present { html, drawing, .. } = frame else {
        panic!("a frame");
    };
    assert_eq!(drawing, Drawing::Adapted);
    assert!(html.contains("color:#d93025"), "{html}");
}

#[test]
fn only_a_dark_picture_on_a_clear_ground_is_given_a_plate() {
    let picture = |drawn: [u8; 4], clear: usize| -> Vec<u8> {
        let mut rgba = [0_u8; 4].repeat(clear);
        rgba.extend(drawn.repeat(100 - clear));
        rgba
    };
    assert!(needs_plate(&picture([0, 0, 0, 255], 60)), "a black logo");
    assert!(
        !needs_plate(&picture([255, 255, 255, 255], 60)),
        "a white logo"
    );
    assert!(!needs_plate(&picture([0, 0, 0, 255], 0)), "a photograph");
    assert!(!needs_plate(&picture([0, 0, 0, 0], 60)), "a spacer");
}

proptest! {
    /// Any ink on any ground, the sender's or the window's, however they pair: at least 4.5:1.
    #[test]
    fn no_recoloured_ink_on_a_recoloured_ground_is_under_the_bound(
        ink in any::<[u8; 3]>(),
        ground in any::<[u8; 3]>(),
        over in any::<[u8; 3]>(),
        alpha in 0.0_f32..=1.0,
    ) {
        let ink = darkened(ink, Role::Ink);
        let ground = darkened(ground, Role::Ground);
        prop_assert!(contrast(ink, ground) >= CONTRAST, "{ink:?} on {ground:?}");
        // A see-through ground over another lies between the two.
        let over = darkened(over, Role::Ground);
        let mixed: [u8; 3] = std::array::from_fn(|i| {
            (f32::from(ground[i]) * alpha + f32::from(over[i]) * (1.0 - alpha)).round() as u8
        });
        prop_assert!(contrast(ink, mixed) >= CONTRAST - 0.05, "{ink:?} on {mixed:?}");
    }
}
