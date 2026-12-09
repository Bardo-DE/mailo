//! What a caller can choose, and what the sanitizer decides on its own.

use crate::support::{self, Css, PREFIX, RemoteImages, SanitizePolicy};
use email_sanitize::{ErrorKind, Sanitizer};

#[test]
fn a_reserved_prefix_is_ascii_words_ending_in_punctuation() {
    for good in ["app-", "APP_", "x-y-"] {
        assert!(
            Sanitizer::builder().reserved_prefix(good).build().is_ok(),
            "{good}"
        );
    }
    for bad in ["", "-", "app", "a pp-", "app\u{e9}-"] {
        let error = Sanitizer::builder()
            .reserved_prefix(bad)
            .build()
            .expect_err(bad);
        assert!(matches!(error.kind(), ErrorKind::Config(_)), "{bad:?}");
    }
}

#[test]
fn a_style_hook_is_for_a_sanitizer_that_removes_css() {
    let error = Sanitizer::builder()
        .css(Css::Scrubbed)
        .style_attribute(&["p"], |style| Some(style.to_owned()))
        .build()
        .expect_err("a hook with CSS kept");
    assert!(matches!(error.kind(), ErrorKind::Config(_)));
}

/// The hook keeps what it returns, on the tags it was given, and nothing on any other.
#[test]
fn a_style_hook_decides_what_stays_of_a_style_attribute() {
    let sanitizer = Sanitizer::builder()
        .style_attribute(&["p", "span"], |style| {
            style
                .contains("text-align:center")
                .then(|| "text-align:center".to_owned())
        })
        .build()
        .expect("a sanitizer");
    let safe = sanitizer
        .sanitize(
            "<p style=\"text-align:center;position:fixed\">a</p>\
             <span style=\"color:red\">b</span><div style=\"text-align:center\">c</div>",
        )
        .expect("sanitized");
    assert_eq!(
        safe.as_str(),
        "<p style=\"text-align:center\">a</p><span>b</span><div>c</div>"
    );
}

/// The list a renderer holds fetching to is what the renderer requests: the URL as it is
/// parsed, not as the sender spelled it.
#[test]
fn remote_fetches_are_the_addresses_a_renderer_requests() {
    let policy = SanitizePolicy {
        remote_images: RemoteImages::Allowed,
        ..SanitizePolicy::CURRENT
    };
    let safe = support::sanitize(
        "<img src=\"HTTPS://CDN.Test/a b.png\"><img src=\"https://cdn.test/a%20b.png\">\
         <img src=\"https://cdn.test/\tc.png\">",
        policy,
    );
    assert_eq!(
        safe.remote_fetches(),
        [
            "https://cdn.test/a%20b.png".to_owned(),
            "https://cdn.test/c.png".to_owned()
        ]
    );
}

/// The reserved prefix keeps the sender out of the program's names, in markup and in CSS.
#[test]
fn the_reserved_names_are_out_of_a_sender_s_markup_and_css() {
    let safe = support::sanitize(
        &format!(
            "<style>.{PREFIX}inset{{padding:0}} [class^={PREFIX}]{{margin:0}}</style>\
             <div class=\"{PREFIX}inset lead\" id=\"{PREFIX}top\">a</div>"
        ),
        SanitizePolicy::FRAME,
    );
    let out = safe.as_str();
    assert!(out.contains("<div class=\"lead\">a</div>"), "{out}");
    assert!(out.contains(".x-app-inset{padding:0}"), "{out}");
    assert!(out.contains("[x-app]{margin:0}"), "{out}");
}

/// A pinned `position` is the sender's to want and the frame's to refuse; the rest of the
/// layout stays.
#[test]
fn a_pinned_position_does_not_survive_kept_css() {
    let safe = support::sanitize(
        "<style>.bar{position:fixed;top:0;color:red}</style>\
         <div style=\"position:sticky;margin:0\">a</div><div style=\"position:absolute\">b</div>",
        SanitizePolicy::FRAME,
    );
    let out = safe.as_str();
    assert!(!out.contains("fixed") && !out.contains("sticky"), "{out}");
    assert!(out.contains("top:0;color:red"), "{out}");
    assert!(
        out.contains("style=\"margin:0\"") && out.contains("position:absolute"),
        "{out}"
    );
}

/// Anything in CSS that builds an address to fetch is gone from a kept sheet.
#[test]
fn nothing_in_kept_css_names_an_address() {
    let safe = support::sanitize(
        "<style>a{background:attr(data-u url);cursor:paint(x);b:-moz-image-rect(url(x),0,0,0,0);\
         c:-webkit-canvas(x);d:-moz-element(#e)}</style><p>x</p>",
        SanitizePolicy::FRAME,
    );
    let out = safe.as_str();
    for token in [
        "attr(",
        "paint(",
        "image-rect(",
        "canvas(",
        "element(",
        "url(",
    ] {
        assert!(!out.contains(token), "{token} in {out}");
    }
}

/// What the default sanitizer is: the allowlist, with nothing the sender's CSS reaches.
#[test]
fn the_default_sanitizer_blocks_remote_images_and_removes_css() {
    let sanitizer = Sanitizer::default();
    let safe = sanitizer
        .sanitize("<style>p{color:red}</style><p style=\"color:red\" class=\"x\">a</p><img src=\"https://t.test/p.gif\">")
        .expect("sanitized");
    let out = safe.as_str();
    assert!(out.contains("<p>a</p>"), "{out}");
    for token in ["style", "class", "t.test", "color"] {
        assert!(!out.contains(token), "{token} in {out}");
    }
    assert_eq!(safe.blocked_remote(), 1);
    assert_eq!(safe.to_string(), safe.as_str());
    assert_eq!(String::from(safe.clone()), safe.into_string());
}
