//! `SendPill`: undo send, a countdown ring and an Undo, then "Sent".
//!
//! The consumer owns the countdown and passes the
//! elapsed share as `progress`; the ring is a `ProgressIndicator { style: Ring }` showing what is
//! left of it, so the arc drains as the share grows. The send is an [`Operation`]: `Running`
//! while it counts (Undo is offered), `Idle` once it is done (Undo goes, and after `ToastHold`
//! the pill slides away). The pill slides up on the frame after it mounts, by a CSS transition.
//!
//! The outbox's states ride on the same pill: a failed [`SendMood`] turns its mark `--danger`, the button
//! can say Cancel or be absent ([`PillAction`]), and a refusal reads as a second line under the
//! text.

stylance::import_style!(css, "send_pill.css");

// The UI kit's own parts, as they sit in this one, and its toast, which is drawn as this is.
const _: &[&str] = &[
    css::ds_progress,
    css::ds_progress_fill,
    css::ds_progress_track,
    css::ds_toast,
    css::ds_toast_action,
];

use crate::widgets::hold_for::{Begin, HoldFor, HoldForIn, use_hold_for};
use crate::widgets::send_mood::SendMood;
use base_machine::time::FRAME_SLACK;
use dioxus::prelude::*;
use mail_ui_model::copy::controls;
use ui_components::base::text::clip::clip_chars;
use ui_components::base::vocab::shown_word;
use ui_components::components::content::title_tip::use_tip;
use ui_components::components::controls::progress::model::{Progress, ProgressStyle};
use ui_components::components::controls::progress::view::ProgressIndicator;
use ui_components::ids::Fraction;
use ui_components::motion::detail::operation::Operation;
use ui_components::prelude::{Icon, IconSize, TipText};
use ui_components::root::common::Common;
use ui_components::style::icon::render::Glyph;
use ui_components::style::tokens::control_size::ControlSize;
use ui_components::style::tokens::delay::DelayToken;

/// What is left of the countdown, for the ring: the whole ring at the start, none at the end.
fn remaining(progress: Fraction) -> Fraction {
    Fraction(1000 - progress.clamped().0)
}

/// What the pill's button offers while counting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PillAction {
    /// "Undo": take back a send in its grace period, or one waiting in the outbox.
    #[default]
    Undo,
    /// "Cancel": the same act, named for a send held for later, or one that failed and is still
    /// in the outbox.
    Cancel,
    /// No button: a send that is under way or has failed for good has nothing to take back.
    Nothing,
}

impl PillAction {
    /// The button's word, or `None` for no button.
    fn word(self) -> Option<&'static str> {
        match self {
            PillAction::Undo => Some(controls::UNDO),
            PillAction::Cancel => Some(controls::CANCEL),
            PillAction::Nothing => None,
        }
    }
}

/// How many characters of a stopped send's words the pill shows: one line of it in the narrowest
/// window, since Blitz cuts a longer one with no `…`.
const STOPPED_WORDS: usize = 48;

/// The undo-send pill.
///
/// `operation` is the send: `Running` while it counts down, `Idle` once it is sent. `Fatal` turns
/// the mark `--danger`. `action` is the button's word while counting (`onundo` hears it either
/// way). `refusal` is a second line under the text: why an Undo or Cancel was refused ("Too late
/// to take it back"), or "No recipients". `stopped` is a send that did not go and is not being
/// tried now: a warning mark stands where the ring was, the words are cut to a line's worth,
/// ending in `…`, with the whole in their tip, a press on them is `onopen`'s and a cross after them is `ondismiss`'s.
/// `note` is a tip on the words of a send that is not stopped.
#[component]
pub fn SendPill(
    text: String,
    progress: Fraction,
    operation: Operation,
    onundo: EventHandler<()>,
    onopen: EventHandler<()>,
    ondismiss: EventHandler<()>,
    #[props(default)] mood: SendMood,
    #[props(default)] action: PillAction,
    #[props(default)] refusal: Option<String>,
    #[props(default)] stopped: bool,
    #[props(default)] note: Option<String>,
    #[props(default)] common: Common,
) -> Element {
    let sent = matches!(operation, Operation::Idle);
    let word = if sent { None } else { action.word() };
    // The pill slides up on the frame after it mounts. Sent: "Sent" stays up for ToastHold, then
    // the pill slides away.
    let entering = use_hold_for(FRAME_SLACK, Begin::AtMount);
    let leaving = use_hold_for(DelayToken::ToastHold.delay(), Begin::OnStart);
    if sent && *leaving.state().peek() == HoldFor::Rest {
        leaving.send_from_render(HoldForIn::Start);
    }
    let shown = match (*entering.state().read(), *leaving.state().read()) {
        (HoldFor::Held(_), _) | (_, HoldFor::Done) => false,
        (HoldFor::Rest | HoldFor::Done, HoldFor::Rest | HoldFor::Held(_)) => true,
    };
    let class = common.class(css::ds_send_pill);
    let data = common.data_attributes();
    let busy = (!sent && !stopped).then_some("true");
    let tip = use_tip(if stopped {
        Some(TipText::new(text.clone()))
    } else {
        note.map(TipText::new)
    });
    let cut = clip_chars(&text, STOPPED_WORDS);
    rsx! {
        div {
            id: common.id.clone(),
            class,
            "data-shown": shown_word(shown),
            "data-mood": mood.attr(),
            "data-stopped": stopped.then_some("true"),
            role: "status",
            "aria-busy": busy,
            "aria-label": common.aria_label.clone(),
            onmounted: move |event| common.mounted(event),
            ..data,
            if stopped {
                span { class: css::ds_send_pill_mark,
                    Glyph { icon: Icon::TriangleAlert, size: IconSize::Compact }
                }
            } else {
                ProgressIndicator {
                    style: ProgressStyle::Ring,
                    progress: Progress::Known(remaining(progress)),
                    size: ControlSize::Small,
                }
            }
            if stopped {
                button {
                    r#type: "button",
                    class: css::ds_send_pill_open,
                    title: tip.native(),
                    onclick: move |_| onopen.call(()),
                    onpointerdown: {
                        let tip = tip.clone();
                        move |_| tip.press()
                    },
                    onmouseover: {
                        let tip = tip.clone();
                        move |event| tip.over(&event)
                    },
                    onmouseleave: {
                        let tip = tip.clone();
                        move |_| tip.out()
                    },
                    onmounted: {
                        let tip = tip.clone();
                        move |event| tip.mounted(&event)
                    },
                    "{cut}"
                }
                {tip.surface()}
                button {
                    r#type: "button",
                    class: css::ds_send_pill_dismiss,
                    "aria-label": controls::DISMISS,
                    onclick: move |_| ondismiss.call(()),
                    Glyph { icon: Icon::X, size: IconSize::Compact }
                }
            } else if let Some(why) = refusal {
                span { class: css::ds_send_pill_text,
                    span { "{text}" }
                    span { class: css::ds_send_pill_why, "{why}" }
                }
            } else {
                span {
                    title: tip.native(),
                    onmouseover: {
                        let tip = tip.clone();
                        move |event| tip.over(&event)
                    },
                    onmouseleave: {
                        let tip = tip.clone();
                        move |_| tip.out()
                    },
                    onmounted: {
                        let tip = tip.clone();
                        move |event| tip.mounted(&event)
                    },
                    "{text}"
                }
                {tip.surface()}
            }
            if let Some(word) = word {
                button {
                    r#type: "button",
                    class: css::ds_send_pill_undo,
                    onclick: move |_| onundo.call(()),
                    "{word}"
                }
            }
        }
    }
}
