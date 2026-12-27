//! The mark on a row of Snoozed or Waiting, whose time is when the conversation comes back: a
//! clock for a snooze, a bell for a reminder; and the clock on one that has come back. Each is
//! named by its tooltip.

use crate::style::css;
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_ui_model::copy;
use ui_components::prelude::*;
use ui_components::style::icon::render::Glyph;

/// When a conversation listed in Snoozed or Waiting comes back, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// Snoozed until then.
    Snoozed(Timestamp),
    /// A reminder, if nobody has answered by then.
    Reminder(Timestamp),
}

impl Due {
    pub fn at(self) -> Timestamp {
        match self {
            Due::Snoozed(at) | Due::Reminder(at) => at,
        }
    }

    /// What its mark says, `when` being its time in words.
    pub fn name(self, when: &str) -> String {
        match self {
            Due::Snoozed(_) => copy::aria::snoozed_until(when),
            Due::Reminder(_) => copy::aria::reminds_you(when),
        }
    }
}

/// `due`'s mark, named `name` ([`Due::name`]).
#[component]
pub fn DueMark(due: Due, name: String) -> Element {
    let (icon, word) = match due {
        Due::Snoozed(_) => (Icon::Clock, "snoozed"),
        Due::Reminder(_) => (Icon::Bell, "reminder"),
    };
    rsx! {
        Tooltip { text: name.clone(),
            span { class: css::draft_mark, role: "img", aria_label: name.clone(), "data-due": word,
                Glyph { icon, size: IconSize::Compact }
            }
        }
    }
}

/// The clock on a conversation that has come back from its snooze, named `name`, in the accent's
/// ink: it stands at its old date, where nothing else says it is back.
#[component]
pub fn BackMark(name: String) -> Element {
    rsx! {
        Tooltip { text: name.clone(),
            span { class: format!("{} {}", css::draft_mark, css::came_back), role: "img", aria_label: name.clone(), "data-came-back": "true",
                Glyph { icon: Icon::Clock, size: IconSize::Compact }
            }
        }
    }
}
