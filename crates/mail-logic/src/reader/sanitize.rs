//! mailo's policy over [`email_sanitize`]: which sanitizers the program builds, and what each
//! keeps.
//!
//! The sanitizing is the library's. What is the program's: the reserved names its own frame
//! elements go by (`mailo-`), the few styles its composer writes that stay when a sender's CSS
//! does not ([`block::allowed_style`](crate::reader::block)), the two ways it asks (a policy), and the
//! version of that policy a render cache names.

use email_sanitize::{Builder, Css, Error, RemoteImages, Sanitized, Sanitizer};
use std::sync::OnceLock;

/// What mailo's own elements in a frame's document are named with (`mailo-inset`, `mailo-quote`):
/// no class, id or selector of a sender's may start with it.
pub(crate) const RESERVED_PREFIX: &str = "mailo-";

/// How aggressively to sanitize, and which revision of that policy this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SanitizePolicy {
    /// Whether the message may reach the network when it renders.
    pub remote_images: RemoteImages,
    /// Whether the sender's CSS survives. Under [`Css::Removed`] one thing of a `style`
    /// attribute stays, on a paragraph, a heading, a list item, a `div`, a `span` or a quote:
    /// the composer's own few styles, each from its fixed set (a size, a palette colour, an
    /// alignment, an indent; `block::style`). Every other declaration, and every other value of
    /// those, goes.
    pub css: Css,
    /// Bumped whenever the policy or the `ammonia` major changes.
    ///
    /// Part of the render cache key. Sanitizer output is never persisted — an upgrade would
    /// otherwise leave every previously-ingested message sanitized under the old rules.
    pub version: u32,
}

impl SanitizePolicy {
    /// The current default: remote images blocked, the sender's CSS removed. The markup is
    /// lowered to blocks (the composer, paste, print), which draw it in mailo's own type and need
    /// none of it.
    pub const CURRENT: SanitizePolicy = SanitizePolicy {
        remote_images: RemoteImages::Blocked,
        css: Css::Removed,
        version: 5,
    };

    /// The reader's frame: remote images blocked until the reader asks, the sender's CSS kept
    /// (scrubbed of everything that fetches or runs). What the frame is rendered, cached and
    /// warmed under.
    pub const FRAME: SanitizePolicy = SanitizePolicy {
        css: Css::Scrubbed,
        ..SanitizePolicy::CURRENT
    };

    /// HTML that goes out again, in a forward: the sender's CSS kept, scrubbed as the frame's is,
    /// and remote images left named, since whoever receives it decides whether to load them.
    /// Nothing is shown under this: the composer draws what it made under [`SanitizePolicy::FRAME`].
    pub const PASSED_ON: SanitizePolicy = SanitizePolicy {
        remote_images: RemoteImages::Allowed,
        ..SanitizePolicy::FRAME
    };
}

/// Sanitize a message body for display, as `policy` says.
///
/// Fails only for markup past the library's limits (too large or too deep to be a message
/// anyone reads): the caller shows the message's text instead.
///
/// ```
/// use mail_logic::reader::{SanitizePolicy, sanitize};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let safe = sanitize(
///     r#"<p>hi</p><script>alert(1)</script><img src="https://tracker.example/p.gif">"#,
///     SanitizePolicy::CURRENT,
/// )?;
/// assert!(safe.as_str().contains("hi"));
/// assert!(!safe.as_str().contains("script"));
/// // A remote image is not fetched unless the reader asks: it is dropped and counted.
/// assert!(!safe.as_str().contains("tracker.example"));
/// assert_eq!(safe.blocked_remote(), 1);
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// [`email_sanitize::ErrorKind::LimitExceeded`] for markup past the limits.
pub fn sanitize(html: &str, policy: SanitizePolicy) -> Result<Sanitized, Error> {
    sanitizer(policy.css, policy.remote_images)?.sanitize(html)
}

/// The sanitizer for `css` and `remote`, built once and shared. `SanitizePolicy::version` is not
/// part of it, because it changes nothing the sanitizer holds; it names the rules in a cache key.
fn sanitizer(css: Css, remote: RemoteImages) -> Result<&'static Sanitizer, Error> {
    static BUILT: [OnceLock<Result<Sanitizer, Error>>; 4] = [const { OnceLock::new() }; 4];
    let at = 2 * usize::from(css == Css::Scrubbed) + usize::from(remote == RemoteImages::Allowed);
    BUILT[at]
        .get_or_init(|| build(css, remote))
        .as_ref()
        .map_err(Error::clone)
}

fn build(css: Css, remote: RemoteImages) -> Result<Sanitizer, Error> {
    let mut builder = Builder::new()
        .remote_images(remote)
        .css(css)
        .reserved_prefix(RESERVED_PREFIX);
    if css == Css::Removed {
        builder = builder.style_attribute(&COMPOSED, crate::reader::block::allowed_style);
    }
    builder.build()
}

/// The elements whose `style` keeps the composer's own styles under [`Css::Removed`]: where the
/// composer writes them, and where Apple Mail's and Gmail's pastes put the same ones.
const COMPOSED: [&str; 11] = [
    "p",
    "div",
    "span",
    "li",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "blockquote",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The composer's styles stay on the elements it writes them on, and nothing else of a
    /// `style` does.
    #[test]
    fn the_composer_s_styles_stay_and_a_sender_s_do_not() {
        let safe = sanitize(
            "<p style=\"text-align:center;position:fixed;background:url(https://t.test/x)\">a</p>\
             <span style=\"color:#d93025;display:none\">b</span><table style=\"text-align:center\"><tr><td>c</td></tr></table>",
            SanitizePolicy::CURRENT,
        )
        .expect("sanitized");
        let out = safe.as_str();
        assert!(
            out.contains("<p style=\"text-align:center\">a</p>"),
            "{out}"
        );
        assert!(
            out.contains("<span style=\"color:#d93025\">b</span>"),
            "{out}"
        );
        assert!(!out.contains("<table style"), "{out}");
    }

    /// A sender cannot name what the program's own elements are called, and the program's
    /// own policy says what that is.
    #[test]
    fn a_sender_s_element_carries_none_of_mailo_s_own_names() {
        let out = sanitize(
            "<div class=\"lead MAILO-inset\" id=\"mailo-inset\">a</div>\
             <p class=\"mailo-quote\" id=\"intro\">b</p><p class=\"mailorder\">c</p>\
             <style>.mailo-inset{padding:0}</style>",
            SanitizePolicy::FRAME,
        )
        .expect("sanitized");
        let out = out.as_str();
        assert!(out.contains("<div class=\"lead\">a</div>"), "{out}");
        assert!(out.contains("<p id=\"intro\">b</p>"), "{out}");
        assert!(out.contains("<p class=\"mailorder\">c</p>"), "{out}");
        assert!(out.contains(".x-mailo-inset{padding:0}"), "{out}");
        assert!(
            !out.to_ascii_lowercase().contains(" class=\"mailo-"),
            "{out}"
        );
    }

    #[test]
    fn the_default_still_drops_the_sender_s_css() {
        let out = sanitize(
            "<style>p{color:red}</style><p class=\"x\" style=\"color:red\" bgcolor=\"red\">Hi</p>",
            SanitizePolicy::CURRENT,
        )
        .expect("sanitized");
        for token in ["<style", "class=", "style=", "bgcolor"] {
            assert!(
                !out.as_str().contains(token),
                "{:?} has {token}",
                out.as_str()
            );
        }
        assert_eq!(SanitizePolicy::CURRENT.remote_images, RemoteImages::Blocked);
    }
}
