//! A message's in-page links ("jump down"): `href="#part"`, followed inside the message and
//! nowhere else.
//!
//! The sanitizer drops every URL with no scheme, a bare fragment among them. So a link to a
//! fragment is carried through it as a `cid:` address of mailo's own ([`carried`]), and written
//! back as a fragment afterwards only where the sanitized message holds the element it names
//! ([`restored`]); any other is left with no address at all. Nothing but a fragment of this same
//! document can come out of it, whatever the sender wrote.

use crate::reader::markup::{self, Tag};
use std::collections::HashSet;

/// How a fragment link is carried through the sanitizer.
const CARRIED: &str = "cid:mailo-fragment/";

/// The sender's `html`, ready for the sanitizer: each link to a fragment carried, and each
/// old-style anchor (`<a name="part">`) given the `id` the sanitizer keeps.
pub(crate) fn carried(html: &str) -> String {
    markup::rewrite(html, |tag| {
        if tag.name() != "a" {
            return None;
        }
        let fragment = tag
            .attr("href")
            .and_then(|href| href.trim().strip_prefix('#'))
            .map(|fragment| format!("{CARRIED}{fragment}"));
        let name = tag
            .attr("name")
            .filter(|_| tag.attr("id").is_none())
            .map(str::to_owned);
        if fragment.is_none() && name.is_none() {
            return None;
        }
        let mut tag = tag.clone();
        if let Some(fragment) = fragment {
            tag.set("href", &fragment);
        }
        if let Some(name) = name {
            tag.set("id", &name);
        }
        Some(tag.written())
    })
}

/// `safe`, the sanitized markup, with each carried link a fragment link again where its target
/// is in it, and a link to nothing where it is not.
pub(crate) fn restored(safe: &str) -> String {
    let mut targets = HashSet::new();
    markup::each(safe, |tag| {
        if let Some(id) = tag.attr("id").filter(|id| !id.is_empty()) {
            targets.insert(id.to_owned());
        }
    });
    markup::rewrite(safe, |tag| {
        let fragment = tag.attr("href")?.strip_prefix(CARRIED)?;
        let held = targets.contains(fragment);
        let mut tag: Tag = tag.clone();
        if held {
            let href = format!("#{fragment}");
            tag.set("href", &href);
        } else {
            tag.remove("href");
        }
        // Followed where it stands: not a new page.
        tag.remove("target");
        Some(tag.written())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_fragment_whose_target_is_in_the_message_comes_back() {
        let safe = "<a href=\"cid:mailo-fragment/part\" target=\"_blank\">down</a>\
                    <a href=\"cid:mailo-fragment/gone\" target=\"_blank\">gone</a>\
                    <h2 id=\"part\">Part</h2>";
        assert_eq!(
            restored(safe),
            "<a href=\"#part\">down</a><a>gone</a><h2 id=\"part\">Part</h2>"
        );
        assert_eq!(
            carried("<a href=\" #part\">x</a><a name=top></a><a href=\"//evil.test/#part\">y</a>"),
            "<a href=\"cid:mailo-fragment/part\">x</a><a name=\"top\" id=\"top\"></a>\
             <a href=\"//evil.test/#part\">y</a>"
        );
    }
}
