//! `ThreadRow`: a mail row's content in a `Row`.
//!
//! A dot, the sender's name and via, subject, snippet, time, tags, star, a trailing `more` action
//! and a hover-strip slot.

stylance::import_style!(pub(super) css, "thread_row.css");

// The UI kit's own parts, as they sit in this one.
const _: &[&str] = &[css::ds_row, css::ds_row_words];

use crate::style::worn::TRUNCATE;
use crate::widgets::thread_row_hooks::{PartHooks, use_back};
use crate::widgets::thread_row_star::StarButton;
use dioxus::prelude::*;
use ui_components::base::press::Press;
use ui_components::base::text::base::dir_of;
use ui_components::base::text::clip::clip_chars;
use ui_components::base::vocab::{Check, RowState, Shortcut};
use ui_components::components::content::text_runs::{TextLine, text};
use ui_components::components::lists::row::row::{Row, relay};
use ui_components::components::lists::row::size::RowSize;
use ui_components::root::common::Common;

/// How many characters of a name the name column holds before it must fade: the column at
/// the narrowest window (980 px), which leaves the list
/// column about 352 px and, after the list's padding, the row's padding and border, the dot
/// column, the grid gaps, the tail (a data-10 time and a chip) and the via mark, about 196 px for
/// the name; at 13.5 / 700 a Karla character averages about 7.4 px.
/// A name within it is drawn whole; only a longer one gets `.ds-truncate`'s end fade, because
/// CSS cannot ask Blitz whether text overflows and a fade on text that fits eats its
/// last letters.
const NAME_BUDGET: usize = 26;

/// The name span's class list: a name longer than the column (what [`clip_chars`] would cut) fades
/// at its end (`.ds-truncate`); one that fits is drawn whole.
fn name_class(name: &str, budget: usize) -> String {
    if clip_chars(name, budget) == name {
        css::ds_thread_name.to_owned()
    } else {
        format!("{} {TRUNCATE}", css::ds_thread_name)
    }
}

/// One mail row: a [`Row`] whose `content` is the thread's own layout.
///
/// `state` is the row's [`RowState`]: whether it is selected, unread, working or disabled, and
/// its part in a drag (`drop`: `Source` while it is the thread being dragged (dimmed), `Target`
/// while something dragged over it would land on it). Its entrance, exit and heal are the
/// enclosing `List`'s. `onclick` receives the press, so the caller can read Shift to peek.
///
/// `more` is one trailing action (a [`RowMore`](ui_components::components::app::row_more::RowMore)) laid
/// out in flow beside the tags in the tail, which ends the first line after the time: it can
/// never cover the time or the text, and the subject and snippet run under it. `strip` is the older raised pill, absolutely placed over the row's right edge; the two
/// are independent. The row's height is [`thread_card_height`](crate::widgets::thread_height::thread_card_height), whichever slots it carries.
///
/// `subject` and `snippet` are [`TextLine`]: a string, or the runs a search hit marked.
/// `on_sender` and `on_time` hear the pointer entering and leaving the name and the time (their
/// own hover cards); `onpointerenter`, `onpointerleave` and `onpointerdown` hear the row itself
/// (the thread card, a drag's start). `onpointerback` hears the pointer leave the name or the
/// time and rest on the row for the card's close grace (`CardClose`): where a row reopens its own
/// card, which the parts' own leave cannot tell, since the pointer may have left for a card
/// floating over the rows (FINDINGS "A part's leave is not the row's enter").
#[component]
pub fn ThreadRow(
    #[props(default)] state: RowState,
    name: String,
    via: Option<Element>,
    #[props(into)] subject: TextLine,
    snippet: Option<TextLine>,
    time: String,
    tags: Element,
    star: Option<(Check, EventHandler<Check>)>,
    #[props(default)] star_shortcut: Option<Shortcut>,
    strip: Option<Element>,
    more: Option<Element>,
    onclick: EventHandler<Press>,
    #[props(default)] on_sender: Option<PartHooks>,
    #[props(default)] on_time: Option<PartHooks>,
    #[props(default)] onpointerenter: Option<EventHandler<PointerEvent>>,
    #[props(default)] onpointerleave: Option<EventHandler<PointerEvent>>,
    #[props(default)] onpointerdown: Option<EventHandler<PointerEvent>>,
    #[props(default)] onpointerback: Option<EventHandler<PointerEvent>>,
    #[props(default)] common: Common,
) -> Element {
    let back = use_back(onpointerback);
    let content = rsx! {
        div { class: css::ds_thread,
            div { class: css::ds_thread_dot,
                span { class: css::ds_dot }
            }
            div { class: css::ds_thread_main,
                div { class: css::ds_thread_from,
                    span {
                        class: name_class(&name, NAME_BUDGET),
                        dir: dir_of(&name),
                        onpointerenter: back.part_enter(on_sender),
                        onpointerleave: back.part_leave(on_sender),
                        "{name}"
                    }
                    if let Some(via) = via {
                        span { class: css::ds_thread_via, {via} }
                    }
                    span { class: css::ds_thread_tail,
                        span {
                            class: css::ds_thread_time,
                            onpointerenter: back.part_enter(on_time),
                            onpointerleave: back.part_leave(on_time),
                            "{time}"
                        }
                        span { class: css::ds_thread_tags,
                            {tags}
                            if let Some(more) = more {
                                {more}
                            }
                        }
                    }
                }
                div {
                    class: "{css::ds_thread_sub} {TRUNCATE}",
                    dir: dir_of(&subject.plain_text()),
                    {text(&subject)}
                }
                if let Some(snippet) = snippet {
                    div {
                        class: "{css::ds_thread_snip} {TRUNCATE}",
                        dir: dir_of(&snippet.plain_text()),
                        {text(&snippet)}
                    }
                }
            }
            if let Some((state, onchange)) = star {
                StarButton { state, onchange, shortcut: star_shortcut }
            }
            if let Some(strip) = strip {
                {strip}
            }
        }
    };
    rsx! {
        Row {
            title: TextLine::default(),
            content,
            state,
            size: RowSize::Card,
            onclick,
            onpointerenter: back.enter(onpointerenter),
            onpointerleave: back.leave(onpointerleave),
            onpointerdown: relay(onpointerdown),
            common,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NAME_BUDGET, name_class};

    const FITS: &str = "ds-thread-name";
    const FADES: &str = "ds-thread-name ds-truncate";

    #[test]
    fn only_a_name_longer_than_its_column_fades() {
        const CASES: &[(&str, &str)] = &[
            ("", FITS),
            ("Dana Okafor", FITS),
            // Exactly the budget: 26 characters.
            ("Abcdefghij Klmnopqrs Tuvwx", FITS),
            ("Abcdefghij Klmnopqrs Tuvwxy", FADES),
            ("Maximilian Alexander von Hohenberg-Wittelsbach", FADES),
            // Characters, not bytes: 21 characters in 24 bytes.
            ("Léa Martin-Ørsted-Åsa", FITS),
        ];
        for (name, want) in CASES {
            assert_eq!(name_class(name, NAME_BUDGET), *want, "{name:?}");
        }
    }
}
