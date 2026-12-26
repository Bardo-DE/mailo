//! The marks that say what is drafted and where it is kept: the pencil on a conversation with an
//! unsent reply, the composer's mark of whether its page is saved, and the mark on a draft that
//! is only on this computer. Each is a glyph, named by its tooltip.

use crate::style::css;
use dioxus::prelude::*;
use mail_ui_model::copy;
use ui_components::prelude::*;
use ui_components::style::icon::render::Glyph;

/// What the composer's mark says of its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeping {
    /// Nothing to save.
    Nothing,
    /// Changes that are not saved yet.
    Changed,
    /// Saved on this computer.
    Saved,
    /// The server's copy says what the page says.
    OnServer,
}

impl Keeping {
    fn word(self) -> &'static str {
        match self {
            Keeping::Nothing => "none",
            Keeping::Changed => "changed",
            Keeping::Saved => "saved",
            Keeping::OnServer => "server",
        }
    }

    fn name(self) -> Option<&'static str> {
        match self {
            Keeping::Nothing => None,
            Keeping::Changed => Some(copy::aria::NOT_YET_SAVED),
            Keeping::Saved => Some(copy::aria::SAVED_HERE),
            Keeping::OnServer => Some(copy::aria::SAVED_ON_SERVER),
        }
    }
}

/// The composer's mark. Its box is the same size whatever it says, so nothing beside it moves.
#[component]
pub fn KeepingMark(keeping: Keeping) -> Element {
    let drawn = match keeping {
        Keeping::Nothing => rsx! {},
        Keeping::Changed => rsx! { span { class: css::kept_dot } },
        Keeping::Saved => rsx! { Glyph { icon: Icon::Check, size: IconSize::Compact } },
        Keeping::OnServer => rsx! { Glyph { icon: Icon::Cloud, size: IconSize::Compact } },
    };
    rsx! {
        span { class: css::kept_mark, "data-kept": keeping.word(),
            if let Some(name) = keeping.name() {
                Tooltip { text: name.to_owned(),
                    span { class: css::draft_mark, role: "img", aria_label: name, {drawn} }
                }
            }
        }
    }
}

/// The pencil on a conversation's row while a reply to it is being written.
#[component]
pub fn ReplyDraftMark() -> Element {
    rsx! {
        Tooltip { text: copy::aria::UNSENT_REPLY.to_owned(),
            span { class: css::draft_mark, role: "img", aria_label: copy::aria::UNSENT_REPLY, "data-reply-draft": "true",
                Glyph { icon: Icon::Pen, size: IconSize::Compact }
            }
        }
    }
}

/// The mark on a draft's row that is only on this computer, though its account keeps drafts on
/// its server.
#[component]
pub fn OnlyHereMark() -> Element {
    rsx! {
        Tooltip { text: copy::aria::ONLY_HERE.to_owned(),
            span { class: css::draft_mark, role: "img", aria_label: copy::aria::ONLY_HERE, "data-only-here": "true",
                Glyph { icon: Icon::Monitor, size: IconSize::Compact }
            }
        }
    }
}
