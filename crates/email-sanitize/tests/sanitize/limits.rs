//! What a stranger's markup may cost: size, nesting, and the CSS inside it.

use email_sanitize::{Css, ErrorKind, Limit, Limits, RemoteImages, Sanitizer};

fn sanitizer(css: Css) -> Sanitizer {
    Sanitizer::builder().css(css).build().expect("a sanitizer")
}

fn limit_of(result: email_sanitize::Result<email_sanitize::Sanitized>) -> Option<Limit> {
    match result.err()?.kind() {
        ErrorKind::LimitExceeded(limit) => Some(*limit),
        _ => None,
    }
}

/// A hundred thousand nested elements is refused before a tree is built of them, as an error
/// and not a stack overflow, in every way of nesting and with every kind of end tag.
#[test]
fn markup_nested_past_the_limit_is_refused_not_built() {
    let sanitizer = sanitizer(Css::Removed);
    let shapes = [
        "<div>".repeat(100_000),
        format!("{}x{}", "<div>".repeat(100_000), "</div>".repeat(100_000)),
        // End tags no parser would honour must not keep the count down.
        "<div></span>".repeat(100_000),
        "<div></p></b>".repeat(100_000),
        "<table>".repeat(100_000),
        "<b><i>".repeat(60_000),
    ];
    for html in &shapes {
        assert_eq!(limit_of(sanitizer.sanitize(html)), Some(Limit::Depth));
    }
}

#[test]
fn markup_inside_the_limit_is_sanitized() {
    let sanitizer = sanitizer(Css::Removed);
    let html = format!("{}x{}", "<div>".repeat(200), "</div>".repeat(200));
    let safe = sanitizer.sanitize(&html).expect("200 levels is within 256");
    assert!(safe.as_str().contains('x'));
    // Siblings, however many, are not depth.
    let flat = "<p>a</p>".repeat(50_000);
    assert!(sanitizer.sanitize(&flat).is_ok());
}

#[test]
fn markup_past_the_input_limit_is_refused() {
    let mut limits = Limits::default();
    limits.max_input = 1000;
    let sanitizer = Sanitizer::builder()
        .limits(limits)
        .build()
        .expect("a sanitizer");
    assert!(sanitizer.sanitize(&"a".repeat(1000)).is_ok());
    assert_eq!(
        limit_of(sanitizer.sanitize(&"a".repeat(1001))),
        Some(Limit::Input)
    );
}

#[test]
fn the_depth_limit_is_the_callers_to_set() {
    let mut limits = Limits::default();
    limits.max_depth = 4;
    let sanitizer = Sanitizer::builder()
        .limits(limits)
        .build()
        .expect("a sanitizer");
    let ok = "<div><div><div><div>x</div></div></div></div>";
    let too_deep = "<div><div><div><div><div>x</div></div></div></div></div>";
    // Short markup is under the limit by its length alone; pad it past the shortcut.
    let pad = "<!-- ".to_owned() + &"-".repeat(200) + " -->";
    assert!(sanitizer.sanitize(&format!("{pad}{ok}")).is_ok());
    assert_eq!(
        limit_of(sanitizer.sanitize(&format!("{pad}{too_deep}"))),
        Some(Limit::Depth)
    );
}

/// A style attribute or a sheet of brackets nested a hundred thousand deep is cut down to
/// nothing, and the rest of the message is still sanitized.
#[test]
fn css_nested_past_the_limit_is_dropped_and_the_stack_survives() {
    let sanitizer = Sanitizer::builder()
        .css(Css::Scrubbed)
        .remote_images(RemoteImages::Blocked)
        .build()
        .expect("a sanitizer");
    let open = "(".repeat(100_000);
    let close = ")".repeat(100_000);
    let attribute = format!("<p style=\"color:red;width:calc{open}{close};margin:0\">hi</p>");
    let safe = sanitizer.sanitize(&attribute).expect("sanitized");
    assert!(
        !safe.as_str().contains("(("),
        "{}",
        &safe.as_str()[..200.min(safe.as_str().len())]
    );
    assert!(safe.as_str().contains("hi"));
    assert!(safe.as_str().contains("color:red"));
    let sheet = format!("<style>a{{width:{open}{close}}} p{{margin:0}}</style><p>hi</p>");
    let safe = sanitizer.sanitize(&sheet).expect("sanitized");
    assert!(!safe.as_str().contains("(("));
    assert!(safe.as_str().contains("p{margin:0}"));
    // Never closed.
    let unclosed = format!("<style>a{{width:{open}</style><p>hi</p>");
    let safe = sanitizer.sanitize(&unclosed).expect("sanitized");
    assert!(!safe.as_str().contains("(("));
}
