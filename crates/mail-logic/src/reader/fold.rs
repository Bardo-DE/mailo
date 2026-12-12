//! A reply's quoted tail, folded: what a message quotes of the one it answers is put behind a
//! small "···" toggle in the frame's document, so a conversation reads as what each person wrote.
//! Opening the toggle is the document's own (`<details>`, which Blitz opens and closes on a click
//! of its `<summary>`), so the reader keeps no state for it.
//!
//! Finding the tail is `email-quote`'s. This is mailo's wrapping of it: the element, its two class
//! names (reserved to the program: [`crate::reader::sanitize`] keeps a sender's markup and CSS from
//! carrying them), the toggle's face and its stylesheet. The toggle's words are the caller's
//! ([`FrameWords`](crate::reader::frame::FrameWords)).
//!
//! Pure functions of the text, so every case is a table test.

use crate::reader::escape_html;

/// The toggle's face: three middle dots, as the composer's quote marker reads.
const TOGGLE: &str = "\u{b7}\u{b7}\u{b7}";

/// What opens the fold, placed where the quoted tail starts. `tip` is the toggle's hover text in
/// the frame's document, which cannot reach the window's copy.
fn opening(tip: &str) -> String {
    let tip = escape_html(tip);
    format!(
        "<details class=\"mailo-quote\"><summary title=\"{tip}\" \
         aria-label=\"{tip}\">{TOGGLE}</summary><div class=\"mailo-quoted\">"
    )
}

/// What closes the fold, after the quoted tail. The tail sits in an element of its own: a closed
/// `<details>` hides the elements after its `<summary>`, never bare text, on Blitz as in the spec's
/// rendering rules, so a plain message's quote would otherwise stay in view.
const CLOSING: &str = "</div></details>";

/// The rules for the toggle, in the frame's own stylesheet: a small quiet pill on its own line, and
/// the quote under it once open. `ink` is the soft ink of the stylesheet it joins.
pub(crate) fn stylesheet(ink: &str) -> String {
    format!(
        "details.mailo-quote {{ margin: 0; }} \
         details.mailo-quote > summary {{ display: inline-block; list-style: none; cursor: pointer; \
         margin: 6px 0; padding: 0 7px; border-radius: 6px; background: rgba(127,127,127,.16); \
         color: {ink}; font-size: 11px; line-height: 15px; letter-spacing: 1px; }} \
         details.mailo-quote[open] > summary {{ margin-bottom: 10px; }}"
    )
}

/// What the quote reader is allowed to look at: the library's own bounds.
fn limits() -> email_quote::Limits {
    email_quote::Limits::default()
}

/// Plain `text` as the frame's markup, escaped by `escape`, with its quoted tail folded behind a
/// toggle that says `tip`.
pub(crate) fn fold_plain(text: &str, tip: &str, escape: impl Fn(&str) -> String) -> String {
    let parts = email_quote::text_tail(text, &limits())
        .and_then(|tail| Some((text.get(..tail.start)?, text.get(tail)?)));
    match parts {
        Some((before, tail)) => {
            format!(
                "{}{}{}{CLOSING}",
                escape(before),
                opening(tip),
                escape(tail)
            )
        }
        None => escape(text),
    }
}

/// `html` (sanitized markup, as the frame shows it) with its quoted tail folded behind a toggle
/// that says `tip`.
pub(crate) fn fold_html(html: &str, tip: &str) -> String {
    let parts = email_quote::html_tail(html, &limits()).and_then(|tail| {
        Some((
            html.get(..tail.start)?,
            html.get(tail.clone())?,
            html.get(tail.end..)?,
        ))
    });
    match parts {
        Some((before, tail, after)) => format!("{before}{}{tail}{CLOSING}{after}", opening(tip)),
        None => html.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIP: &str = "Show Quoted Text";

    /// The fold wraps exactly the tail, and a message without one is left as it was.
    #[test]
    fn the_fold_is_a_details_around_the_tail() {
        let html = "<p>Yes.</p><blockquote>Ten?</blockquote>";
        let folded = fold_html(html, TIP);
        assert!(
            folded.starts_with("<p>Yes.</p><details class=\"mailo-quote\"><summary")
                && folded.ends_with("<blockquote>Ten?</blockquote></div></details>"),
            "{folded}"
        );
        assert_eq!(fold_html("<p>Thanks.</p>", TIP), "<p>Thanks.</p>");
        let plain = fold_plain("Yes.\n> Ten?\n", TIP, |text| text.replace('>', "&gt;"));
        assert!(
            plain.starts_with("Yes.\n<details class=\"mailo-quote\">")
                && plain.ends_with("&gt; Ten?\n</div></details>"),
            "{plain}"
        );
    }

    /// The toggle says what the caller says, escaped: the words are the caller's and may hold
    /// anything.
    #[test]
    fn the_toggle_says_the_callers_words() {
        let folded = fold_html(
            "<p>Yes.</p><blockquote>Ten?</blockquote>",
            "Zitat \"zeigen\" <b>",
        );
        assert!(
            folded.contains("title=\"Zitat &quot;zeigen&quot; &lt;b&gt;\""),
            "{folded}"
        );
        assert!(
            folded.contains("aria-label=\"Zitat &quot;zeigen&quot; &lt;b&gt;\""),
            "{folded}"
        );
    }

    /// Every language's example is an introduction to every path that reads the words: the
    /// matcher, the fold of a plain tail, the fold of an HTML tail, and the block parser over
    /// plain text and over HTML.
    #[test]
    fn every_language_is_recognised_by_every_path() {
        use crate::reader::{Block, SanitizePolicy, from_html, from_text, sanitize};
        use email_sanitize::RemoteImages;
        use mail_domain::mime::Flowed;

        fn attributed(blocks: &[Block]) -> bool {
            blocks.iter().any(|block| {
                matches!(
                    block,
                    Block::Quote {
                        attribution: Some(_),
                        ..
                    }
                )
            })
        }

        for language in email_quote::languages() {
            let name = language.name();
            let line = language.example();
            assert!(email_quote::is_attribution(line), "{name}: matcher: {line}");

            let plain = format!("Fine.\n\n{line}\n> Ten?\n");
            let folded = fold_plain(&plain, TIP, str::to_owned);
            assert!(
                folded.contains(&format!("<div class=\"mailo-quoted\">{line}\n> Ten?\n")),
                "{name}: plain fold: {folded}"
            );

            let html = format!("<p>Fine.</p><p>{line}</p><blockquote><p>Ten?</p></blockquote>");
            let folded = fold_html(&html, TIP);
            assert!(
                folded.contains(&format!("mailo-quoted\"><p>{line}</p>")),
                "{name}: html fold: {folded}"
            );

            let document = from_text(&format!("Fine.\n\n{line}\n> Ten?\n"), Flowed::Fixed);
            assert!(attributed(&document.blocks), "{name}: block text");

            let safe = sanitize(
                &format!("<p>{line}</p><blockquote><p>Ten?</p></blockquote>"),
                SanitizePolicy {
                    remote_images: RemoteImages::Allowed,
                    ..SanitizePolicy::CURRENT
                },
            )
            .expect("sanitized");
            let document = from_html(&safe, &[], RemoteImages::Blocked);
            assert!(attributed(&document.blocks), "{name}: block html");
        }
    }
}
