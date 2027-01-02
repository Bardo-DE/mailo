//! The HTML a forward passes on, made from the message's own.

use crate::reader::{SanitizePolicy, escape_html, sanitize};

/// The HTML that goes under what is written when a message is forwarded: its `header` lines,
/// then `html`, the message's own, sanitised as mail going out ([`SanitizePolicy::PASSED_ON`]).
/// A fragment with its lines ended by line feeds, which `cid:` references name bare.
///
/// `None` when nothing of `html` is left to show, or it is past the sanitizer's limits: the
/// message is then passed on as text.
pub fn passed_on(header: &[String], html: &str) -> Option<String> {
    // Past the sanitizer's limits nothing is drawn: the message is passed on as text.
    let safe = sanitize(html, SanitizePolicy::PASSED_ON).ok()?;
    if safe.as_str().trim().is_empty() {
        return None;
    }
    let head: Vec<String> = header.iter().map(|line| escape_html(line)).collect();
    // The sanitizer writes the style for the inside of a quoted attribute.
    let opened = match safe.body_style() {
        Some(style) => format!("<div style=\"{style}\">"),
        None => "<div>".to_owned(),
    };
    let passed = format!(
        "<div>{}</div><br>{opened}{}</div>",
        head.join("<br>"),
        safe.as_str()
    );
    Some(bare_cids(&passed.replace('\r', "")))
}

/// `html` with `cid:<id>`, as some senders write it, naming `cid:id`: the spelling a message's
/// picture parts are matched by.
fn bare_cids(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some((before, after)) = rest.split_once("cid:") {
        out.push_str(before);
        out.push_str("cid:");
        let bracketed = [("&lt;", "&gt;"), ("<", ">")]
            .into_iter()
            .find_map(|(open, close)| after.strip_prefix(open)?.split_once(close));
        match bracketed {
            Some((id, tail)) if !id.contains(['"', '\'', ' ']) => {
                out.push_str(id);
                rest = tail;
            }
            _ => rest = after,
        }
    }
    out.push_str(rest);
    out
}

/// Which of the pictures of `sizes` go within `room` bytes: all of them, less the largest, one at
/// a time, until what is left fits.
pub fn fitting(sizes: &[u64], room: u64) -> Vec<bool> {
    let mut kept = vec![true; sizes.len()];
    let mut total = sizes
        .iter()
        .fold(0u64, |sum, size| sum.saturating_add(*size));
    let mut largest: Vec<(u64, usize)> = sizes.iter().copied().zip(0..).collect();
    largest.sort_unstable_by(|a, b| b.cmp(a));
    for (size, at) in largest {
        if total <= room {
            break;
        }
        if let Some(keep) = kept.get_mut(at) {
            *keep = false;
        }
        total = total.saturating_sub(size);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_passed_on_keeps_links_and_pictures_and_runs_nothing() {
        let header = [
            "---------- Forwarded message ----------".to_owned(),
            "From: A <a@example.test>".to_owned(),
        ];
        let html = "<script>alert(1)</script><form action=\"https://t.test/f\"><input></form>\r\n\
                    <p onclick=\"x()\"><a href=\"https://example.test/page\">the page</a></p>\
                    <img src=\"cid:<logo@example.test>\"><img src=\"https://cdn.test/a.png\">";
        let out = passed_on(&header, html).expect("something to pass on");
        for kept in [
            "From: A &lt;a@example.test&gt;",
            "href=\"https://example.test/page\"",
            "src=\"cid:logo@example.test\"",
            "src=\"https://cdn.test/a.png\"",
        ] {
            assert!(out.contains(kept), "{kept} in {out}");
        }
        for gone in ["<script", "alert", "<form", "<input", "onclick", "\r"] {
            assert!(!out.contains(gone), "{gone:?} in {out}");
        }
        assert_eq!(passed_on(&header, "<script>alert(1)</script>"), None);
    }

    #[test]
    fn the_largest_pictures_are_left_out_first() {
        assert_eq!(fitting(&[5, 50, 20], 100), [true, true, true]);
        assert_eq!(fitting(&[5, 50, 20], 30), [true, false, true]);
        assert_eq!(fitting(&[5, 50, 20], 5), [true, false, false]);
        assert_eq!(fitting(&[5, 50, 20], 0), [false, false, false]);
    }
}
