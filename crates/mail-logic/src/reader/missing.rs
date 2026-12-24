//! A picture the frame will not draw — blocked, or a part the message does not carry — keeps
//! its place: a quiet box of the size the mail gives it, with its alt text.
//!
//! A tracking pixel or a spacer shows nothing, as it would have ([`is_spacer`]).

use crate::reader::block::is_spacer;
use crate::reader::markup::{self, Tag};

/// The class of the box, one of mailo's own (the sanitizer keeps a sender from carrying it).
pub(crate) const CLASS: &str = "mailo-missing";

/// The box's rules, in the frame's own stylesheet; `ink` is the soft ink of the sheet it joins.
pub(crate) fn stylesheet(ink: &str) -> String {
    format!(
        ".{CLASS} {{ display: inline-block; box-sizing: border-box; max-width: max(100%, 64px); \
         overflow: hidden; vertical-align: bottom; border: 1px solid rgba(127,127,127,.45); \
         background: rgba(127,127,127,.08); padding: 1px 3px; font-size: 12px; \
         line-height: 14px; color: {ink}; }}"
    )
}

/// `html`, a frame's markup with the message's own pictures embedded, with a box where each
/// picture that has nothing to draw stood.
pub(crate) fn boxed(html: &str) -> String {
    markup::rewrite(html, |tag| {
        if tag.name() != "img" || draws(tag) || pixel(tag) {
            return None;
        }
        Some(placeholder(tag))
    })
}

/// Whether `img` has a source the frame can draw from: a part not embedded is still a `cid:`.
fn draws(img: &Tag) -> bool {
    let source = img
        .attr("src")
        .is_some_and(|src| !src.trim().is_empty() && !src.trim().starts_with("cid:"));
    source || img.attr("srcset").is_some()
}

/// What `img`'s style or, short of that, its attribute gives its `side`, as CSS.
fn size(img: &Tag, side: &str) -> Option<String> {
    let styled = img.attr("style").and_then(|style| {
        style.split(';').rev().find_map(|declaration| {
            let (name, value) = declaration.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case(side)
                .then(|| value.replace("!important", "").trim().to_owned())
        })
    });
    styled.or_else(|| {
        let written = img.attr(side)?.trim();
        let (number, unit) = match written.strip_suffix('%') {
            Some(number) => (number, "%"),
            None => (written.strip_suffix("px").unwrap_or(written), "px"), // pixels unsaid
        };
        number
            .trim()
            .parse::<u32>()
            // not a number: no size said
            .ok()
            .map(|number| format!("{number}{unit}"))
    })
}

fn pixel(img: &Tag) -> bool {
    let pixels = |side| {
        size(img, side)?
            .trim_end_matches("px")
            .trim()
            .parse::<u32>()
            // a size in another unit is not a pixel's
            .ok()
    };
    is_spacer(pixels("width"), pixels("height"))
}

fn placeholder(img: &Tag) -> String {
    let mut style = String::new();
    for side in ["width", "height"] {
        match size(img, side) {
            Some(size) => style.push_str(&format!("{side}:{size};")),
            None => style.push_str(&format!("min-{side}:16px;")),
        }
    }
    // An old `align` floats a picture; its box floats with it.
    let align = img.attr("align").map(str::to_ascii_lowercase);
    if let Some(side @ ("left" | "right")) = align.as_deref() {
        style.push_str(&format!("float:{side};"));
    }
    // The sender's own style last: a picture they hide or float is a box hidden or floated.
    if let Some(own) = img.attr("style") {
        style.push_str(own);
    }
    let class = match img.attr("class") {
        Some(own) => format!("{CLASS} {own}"),
        None => CLASS.to_owned(),
    };
    let mut span = Tag::new("span");
    span.set("class", &class);
    span.set("style", &style);
    if let Some(id) = img.attr("id") {
        span.set("id", id);
    }
    // An attribute's value as written is text already, but for a bare bracket.
    let alt = img
        .attr("alt")
        .unwrap_or_default() // no alt: an empty box
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("{}{alt}</span>", span.written())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_with_nothing_to_draw_is_a_box_and_a_pixel_is_nothing() {
        let hero = boxed("<img alt=\"Hero\" width=\"600\" height=\"200\">");
        assert_eq!(
            hero,
            "<span class=\"mailo-missing\" style=\"width:600px;height:200px;\">Hero</span>"
        );
        assert!(boxed("<img src=\"cid:gone@x\" alt=\"a\">").starts_with("<span"));
        for kept in [
            "<img src=\"data:image/png;base64,AA==\">",
            "<img width=\"1\" height=\"1\">",
            "<img style=\"width: 1px; height: 1px\">",
        ] {
            assert_eq!(boxed(kept), kept);
        }
    }
}
