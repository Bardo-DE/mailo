use super::{Context, Prefix, Settings, scrub_style_elements};
use std::borrow::Cow;

/// The program's reserved prefix in these tests, and a depth that is the crate's default.
const PREFIX: &str = "app-";
const DEPTH: usize = 64;

fn settings(prefix: Option<&Prefix>, max_depth: usize) -> Settings<'_> {
    Settings { prefix, max_depth }
}

/// `css` scrubbed with the reserved prefix in force.
fn scrub(css: &str, context: Context) -> Cow<'_, str> {
    let prefix = Prefix::new(PREFIX);
    super::scrub(css, context, &settings(prefix.as_ref(), DEPTH))
}

/// `css` scrubbed with no reserved prefix, and the nesting allowed to reach `depth`.
fn scrub_to(css: &str, context: Context, depth: usize) -> String {
    super::scrub(css, context, &settings(None, depth)).into_owned()
}

#[test]
fn what_fetches_or_runs_is_removed_and_the_rest_kept() {
    const SHEET: &[(&str, &str)] = &[
        ("p{color:red}", "p{color:red}"),
        (
            "body{background:url(https://t.test/x)}",
            "body{background:none}",
        ),
        ("a{background:URL( 'x' )}", "a{background:none}"),
        // The renderer's tokenizer decodes the escape to `url(`; so does this one.
        (
            "a{background:u\\72l(https://t.test/x)}",
            "a{background:none}",
        ),
        (
            "@import url(https://t.test/s.css);p{margin:0}",
            "p{margin:0}",
        ),
        ("@IMPORT 'https://t.test/s.css';p{margin:0}", "p{margin:0}"),
        ("a{background:image-set('x.png' 1x)}", "a{background:none}"),
        (
            "a{background:-webkit-image-set(url(x) 1x)}",
            "a{background:none}",
        ),
        (
            "a{background-image:src(\"https://t.test/x\")}",
            "a{background-image:none}",
        ),
        ("a{width:expression(alert(1))}", "a{width:none}"),
        ("a{-moz-binding:url(x.xml#b);color:red}", "a{color:red}"),
        ("a{behavior:url(x.htc)}", "a{}"),
        // Only a declaration's name: a selector, a class or a longer property keeps its rule.
        (
            ".behavior a:hover{color:red} p{margin:0}",
            ".behavior a:hover{color:red} p{margin:0}",
        ),
        (".no-behavior{color:red}", ".no-behavior{color:red}"),
        ("a{scroll-behavior:smooth}", "a{scroll-behavior:smooth}"),
        ("a{background:curl(x)}", "a{background:curl(x)}"),
        // A quote inside an unquoted url, or a url( in a comment, loses nothing after it.
        (
            "a{background:url(it's.png)} p{margin:0}",
            "a{background:none} p{margin:0}",
        ),
        ("/* see url( */ p{margin:0}", " p{margin:0}"),
        (
            "a{background:url(\"a)b\")} p{margin:0}",
            "a{background:none} p{margin:0}",
        ),
        // Escapes in strings are characters, not text.
        (
            "li:before{content:\"\\2022\"}",
            "li:before{content:\"\u{2022}\"}",
        ),
        (
            "i:before{content:\"\\f101\"}",
            "i:before{content:\"\u{f101}\"}",
        ),
        // A `<` is never written raw.
        ("a{content:\"\\3c/style>\"}", "a{content:\"\\3c /style>\"}"),
        ("<!-- p{margin:0} -->", " p{margin:0} "),
        (
            "@media (min-width:600px){.x{background:url(y);color:red}}",
            "@media (min-width:600px){.x{background:none;color:red}}",
        ),
        ("ul>li{margin:0}", "ul>li{margin:0}"),
        (".x{font-family:'Ünï'}", ".x{font-family:'Ünï'}"),
        // A sheet that is walked writes its strings with cssparser's quotes.
        (
            "@media print{.x{font-family:'Ünï'}}",
            "@media print{.x{font-family:\"Ünï\"}}",
        ),
    ];
    for (css, want) in SHEET {
        assert_eq!(scrub(css, Context::Rules), *want, "{css}");
    }
    const ATTRIBUTE: &[(&str, &str)] = &[
        ("color:#fff;padding:24px", "color:#fff;padding:24px"),
        ("background:url(https://t.test/x)", "background:none"),
        ("behavior:url(x.htc);color:red", "color:red"),
        ("scroll-behavior:smooth", "scroll-behavior:smooth"),
    ];
    for (css, want) in ATTRIBUTE {
        assert_eq!(scrub(css, Context::Declarations), *want, "{css}");
    }
}

/// No rule of the sender's names one of the program's own elements: a class, an `#id` or an
/// identifier starting `app-` gains an `x-`, an attribute selector that names `app` matches
/// nothing, and the rest is as it was.
#[test]
fn the_reserved_names_are_out_of_a_sender_s_reach() {
    const SHEET: &[(&str, &str)] = &[
        (
            ".app-inset{padding:0!important}",
            ".x-app-inset{padding:0!important}",
        ),
        (
            "div.APP-Quote{display:none}",
            "div.x-APP-Quote{display:none}",
        ),
        ("#app-inset{margin:0}", "#x-app-inset{margin:0}"),
        ("[class^=app]{margin:0}", "[x-app]{margin:0}"),
        ("div[class*=\"App-in\"]{margin:0}", "div[x-app]{margin:0}"),
        ("[class=lead]{margin:0}", "[class=lead]{margin:0}"),
        (".apple{margin:0}", ".apple{margin:0}"),
        ("[class^=apple]{margin:0}", "[class^=apple]{margin:0}"),
        // Escapes decode before the name is judged, and the check holds in every context.
        ("[class^=\\61pp]{margin:0}", "[x-app]{margin:0}"),
        (":is([class^=app]){margin:0}", ":is([x-app]){margin:0}"),
        (
            ":is(div,[class^=\"\\61 pp-\"]){margin:0}",
            ":is(div,[x-app]){margin:0}",
        ),
        (
            "@media print{.app-inset{padding:0}}",
            "@media print{.x-app-inset{padding:0}}",
        ),
    ];
    for (css, want) in SHEET {
        assert_eq!(scrub(css, Context::Rules), *want, "{css}");
    }
}

/// A prefix is ASCII word characters ending in `-` or `_`.
#[test]
fn only_a_well_formed_prefix_is_one() {
    for good in ["app-", "APP_", "x-y-"] {
        assert!(Prefix::new(good).is_some(), "{good}");
    }
    for bad in ["", "-", "app", "a pp-", "ap\u{e9}-", "app-/"] {
        assert!(Prefix::new(bad).is_none(), "{bad:?}");
    }
}

/// Each function that can fetch becomes `none`, whatever its arguments say.
#[test]
fn every_function_that_can_fetch_is_written_as_none() {
    for function in [
        "url",
        "src",
        "image",
        "image-set",
        "-webkit-image-set",
        "cross-fade",
        "-webkit-cross-fade",
        "element",
        "-moz-element",
        "-moz-image-rect",
        "-webkit-canvas",
        "-webkit-attr",
        "paint",
        "attr",
        "ATTR",
        "AlphaImageLoader",
        "expression",
    ] {
        let css = format!("a{{background:{function}(data-x url,'https://t.test/x')}}");
        assert_eq!(
            scrub(&css, Context::Rules),
            "a{background:none}",
            "{function}"
        );
    }
    // `attr()` builds a URL out of an attribute the sender wrote; even the plain use goes.
    assert_eq!(
        scrub("a{content:attr(title)}", Context::Rules),
        "a{content:none}"
    );
}

/// A sender's element does not stay where the program's own interface would be.
#[test]
fn a_pinned_position_is_dropped_and_the_others_are_kept() {
    const SHEET: &[(&str, &str)] = &[
        ("a{position:fixed;color:red}", "a{color:red}"),
        ("a{color:red;POSITION : Sticky !important}", "a{color:red;}"),
        ("a{position:-webkit-sticky}", "a{}"),
        ("a{p\\6fsition:fixed}", "a{}"),
        (
            "a{position:relative;top:1px}",
            "a{position:relative;top:1px}",
        ),
        ("a{position:absolute}", "a{position:absolute}"),
        (
            "a{background-position:fixed}",
            "a{background-position:fixed}",
        ),
    ];
    for (css, want) in SHEET {
        assert_eq!(scrub(css, Context::Rules), *want, "{css}");
    }
    assert_eq!(
        scrub("position:fixed;margin:0", Context::Declarations),
        "margin:0"
    );
}

/// Nested past the limit, the declaration or the rule holding it goes; the rest stays. A
/// hundred thousand brackets must not take the stack with them.
#[test]
fn what_nests_past_the_limit_is_dropped_whole() {
    let open = "(".repeat(100_000);
    let close = ")".repeat(100_000);
    let in_a_rule = format!("a{{color:red;width:{open}{close}}} p{{margin:0}}");
    assert_eq!(
        scrub_to(&in_a_rule, Context::Rules, 64),
        "a{color:red;} p{margin:0}"
    );
    let declarations = format!("color:red;width:calc{open}{close};margin:0");
    assert_eq!(
        scrub_to(&declarations, Context::Declarations, 64),
        "color:red;margin:0"
    );
    // In a rule's prelude: the rule goes with its block.
    let media = format!("@media {open}{close}{{p{{margin:0}}}} i{{color:red}}");
    assert_eq!(scrub_to(&media, Context::Rules, 64), " i{color:red}");
    // Curly brackets count the same.
    let curly = format!(
        "a{{{}x{}}} b{{c:d}}",
        "{".repeat(100_000),
        "}".repeat(100_000)
    );
    assert!(scrub_to(&curly, Context::Rules, 64).ends_with("b{c:d}"));
    // Never closed: whatever it swallowed goes with it.
    let unclosed = format!("a{{color:red;width:{open}");
    assert!(!scrub_to(&unclosed, Context::Rules, 64).contains("(("));
    // A run inside the limit is kept.
    assert_eq!(scrub_to("a{b:((c))}", Context::Rules, 8), "a{b:((c))}");
    // Nothing round it to drop: nothing is kept.
    assert_eq!(scrub_to(&open, Context::Value, 64), "");
}

/// Dropping a token (a comment, `<`, `<!--`) or writing one anew (`none`, a number in its own
/// form) never leaves two tokens that read back as one, so a second scrub changes nothing.
#[test]
fn tokens_the_walk_leaves_side_by_side_stay_apart() {
    const SHEET: &[(&str, &str)] = &[
        // The case the idempotence property found: `a` before `.0` read back as `a0`.
        ("<script>x</script>a.0", "script>x/script>a/**/0.0"),
        ("p{color:a/**/b}", "p{color:a/**/b}"),
        ("p{width:1<2px}", "p{width:1/**/2px}"),
        ("p{margin:a<-b}", "p{margin:a/**/-b}"),
        ("p{background:a url(x)}", "p{background:a none}"),
        ("p{background:a/**/url(x)}", "p{background:a/**/none}"),
        ("a<b{color:red}", "a/**/b{color:red}"),
        ("p{x:#a<b}", "p{x:#a/**/b}"),
    ];
    for (css, kept) in SHEET {
        let once = scrub(css, Context::Rules);
        assert_eq!(once, *kept, "{css}");
        assert_eq!(scrub(&once, Context::Rules), once, "{css} scrubbed twice");
    }
}

#[test]
fn plain_css_is_handed_back_as_it_came() {
    for css in [
        "color:#fff;padding:24px",
        "p{margin:0}",
        "td{vertical-align:top}",
    ] {
        assert!(
            matches!(scrub(css, Context::Declarations), Cow::Borrowed(_)),
            "{css}"
        );
    }
}

#[test]
fn only_the_text_inside_style_elements_is_scrubbed() {
    let html =
        "<style>p{background:url(x)}</style><p>url(y)</p><STYLE media=\"all\">@import 'z';</STYLE>";
    assert_eq!(
        scrub_style_elements(html, &settings(None, DEPTH)),
        "<style>p{background:none}</style><p>url(y)</p><STYLE media=\"all\"></STYLE>"
    );
}
