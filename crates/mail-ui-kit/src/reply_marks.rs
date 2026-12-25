//! The marks on a message that has been replied to or forwarded, the same in a list row and in
//! the reader.

use crate::style::css;
use dioxus::prelude::*;
use mail_domain::{ReplyMark, ReplyMarks};
use mail_ui_model::copy;
use ui_components::prelude::*;
use ui_components::style::icon::render::Glyph;

/// One small glyph for each of `marks`, named for what was done. Its tooltip says the same.
#[component]
pub fn ReplyMarkGlyphs(marks: ReplyMarks) -> Element {
    rsx! {
        for mark in marks.iter() {
            {glyph(mark)}
        }
    }
}

fn glyph(mark: ReplyMark) -> Element {
    let (icon, name, word) = match mark {
        ReplyMark::Replied => (Icon::Reply, copy::aria::REPLIED, "replied"),
        ReplyMark::Forwarded => (Icon::Forward, copy::aria::FORWARDED, "forwarded"),
    };
    rsx! {
        Tooltip { key: "{word}", text: name.to_owned(),
            span { class: css::reply_mark, role: "img", aria_label: name, "data-reply-mark": word,
                Glyph { icon, size: IconSize::Compact }
            }
        }
    }
}
