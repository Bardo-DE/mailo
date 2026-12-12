//! Hostile HTML for the reader: the `PAYLOADS` table of email-sanitize's adversarial suite
//! (email-rs, crates/email-sanitize/tests/sanitize/adversarial.rs, as of email-sanitize 0.1.1), each
//! a name and the markup. Kept here as data: the sanitizer is a crates.io dependency now, and its
//! tests are not part of what mailo builds.

/// Name, then the markup.
pub(crate) const PAYLOADS: &[(&str, &str)] = &[
    ("plain script", "<script>alert(1)</script>"),
    ("img onerror", "<img src=x onerror=alert(1)>"),
    ("svg onload", "<svg onload=alert(1)>"),
    ("body onload", "<body onload=alert(1)>x</body>"),
    (
        "details ontoggle",
        "<details ontoggle=alert(1) open>x</details>",
    ),
    ("javascript href", r#"<a href="javascript:alert(1)">x</a>"#),
    ("uppercase scheme", r#"<a href="jAvAsCrIpT:alert(1)">x</a>"#),
    ("leading space", r#"<a href=" javascript:alert(1)">x</a>"#),
    ("embedded tab", "<a href=\"java\tscript:alert(1)\">x</a>"),
    (
        "embedded newline",
        "<a href=\"java\nscript:alert(1)\">x</a>",
    ),
    (
        "entity encoded",
        r#"<a href="&#106;avascript:alert(1)">x</a>"#,
    ),
    ("hex entity", r#"<a href="&#x6a;avascript:alert(1)">x</a>"#),
    (
        "colon entity",
        r#"<a href="javascript&colon;alert(1)">x</a>"#,
    ),
    ("vbscript", r#"<a href="vbscript:msgbox(1)">x</a>"#),
    (
        "data html",
        r#"<a href="data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==">x</a>"#,
    ),
    (
        "iframe srcdoc",
        r#"<iframe srcdoc="<script>alert(1)</script>"></iframe>"#,
    ),
    (
        "object data",
        r#"<object data="javascript:alert(1)"></object>"#,
    ),
    ("embed src", r#"<embed src="javascript:alert(1)">"#),
    (
        "form formaction",
        r#"<form><button formaction="javascript:alert(1)">x</button></form>"#,
    ),
    (
        "meta refresh",
        r#"<meta http-equiv="refresh" content="0;url=javascript:alert(1)">"#,
    ),
    (
        "base tag",
        r#"<base href="javascript:"><a href="alert(1)">x</a>"#,
    ),
    // Mutation XSS: the payload is inert until a browser re-parses the serialized output.
    (
        "noscript mXSS",
        r#"<noscript><p title="</noscript><img src=x onerror=alert(1)>">"#,
    ),
    (
        "style mXSS",
        r#"<style><img src=x onerror=alert(1)></style>"#,
    ),
    (
        "textarea mXSS",
        r#"<textarea><img src=x onerror=alert(1)></textarea>"#,
    ),
    (
        "svg foreignObject",
        r#"<svg><foreignObject><script>alert(1)</script></foreignObject></svg>"#,
    ),
    (
        "xlink href",
        r#"<svg><use xlink:href="javascript:alert(1)"/></svg>"#,
    ),
    (
        "css expression",
        r#"<div style="width:expression(alert(1))">x</div>"#,
    ),
    (
        "import in style",
        r#"<style>@import url("javascript:alert(1)");</style>"#,
    ),
];
