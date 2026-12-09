#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]
#![warn(missing_docs)]

mod body;
mod css;
mod depth;
mod error;
mod limits;
mod sanitizer;

pub use error::{Error, ErrorKind, Limit, Result};
pub use limits::Limits;
pub use sanitizer::{Builder, Css, RemoteImages, Sanitized, Sanitizer};

use std::borrow::Cow;

/// A declaration list (the value of a `style` attribute) with everything in it that fetches or
/// runs taken out: see the README for what is removed. Nothing is
/// reserved, and nesting past [`Limits::default`]'s `max_css_depth` drops the declaration
/// holding it.
///
/// Borrows `css` back when there was nothing to change.
///
/// ```
/// let scrubbed = email_sanitize::scrub_declarations("color:red;background:url(https://t.example/x)");
/// assert_eq!(scrubbed, "color:red;background:none");
/// ```
#[must_use]
pub fn scrub_declarations(css: &str) -> Cow<'_, str> {
    css::scrub(css, css::Context::Declarations, &default_settings())
}

/// A stylesheet (the text of a `<style>` element) with everything in it that fetches or runs
/// taken out, and `@import` removed. Borrows `css` back when there was nothing to change.
///
/// ```
/// let scrubbed = email_sanitize::scrub_stylesheet("@import url(https://t.example/s.css); p{margin:0}");
/// assert_eq!(scrubbed, " p{margin:0}");
/// ```
#[must_use]
pub fn scrub_stylesheet(css: &str) -> Cow<'_, str> {
    css::scrub(css, css::Context::Rules, &default_settings())
}

fn default_settings() -> css::Settings<'static> {
    css::Settings {
        prefix: None,
        max_depth: Limits::default().max_css_depth,
    }
}
