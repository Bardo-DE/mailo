//! How the window shows work that has not finished, in the three ways it does: [`Outline`] where
//! content is on its way (rows in outline), [`Pending`] where the wait has no count (a small
//! spinner leading the words), [`Meter`] where it has one (the words above a full-width bar).
//! Only ds's own pieces are used and no word is written here: each caller brings its own.

use crate::style::css;
use dioxus::prelude::*;
use ui_components::components::content::label::{LabelRole, LabelStyle};
use ui_components::components::controls::progress::model::{Progress, ProgressStyle};
use ui_components::components::controls::progress::view::ProgressIndicator;
use ui_components::motion::detail::operation::{Operation, PendingToken};
use ui_components::prelude::*;
use ui_components::style::tokens::control_size::ControlSize;

/// Rows in outline where content will be: two lines each, the third row's title short. The same
/// rows whichever pane waits, so only how many differs.
#[component]
pub fn Outline(rows: usize) -> Element {
    rsx! {
        div { class: css::outline, "aria-busy": "true",
            for n in 0..rows {
                SkeletonRow {
                    key: "{n}",
                    lines: if n % 3 == 2 { SkeletonLines::One } else { SkeletonLines::Two },
                }
            }
        }
    }
}

/// A wait with no count: one small spinner, turning while this is drawn, then `label`.
#[component]
pub fn Pending(label: String) -> Element {
    let running = use_hook(|| Operation::Running(PendingToken::start()));
    rsx! {
        div { class: css::pending, role: "status",
            ProgressIndicator {
                style: ProgressStyle::Spinner,
                progress: Progress::Unknown(running),
                size: ControlSize::Small,
            }
            Label { text: label, role: LabelRole::Secondary }
        }
    }
}

/// Known progress: `label` above a bar across the width, filled `thousandths` of the way.
#[component]
pub fn Meter(label: String, thousandths: u16) -> Element {
    rsx! {
        div { class: css::meter, role: "status",
            Label { text: label.clone(), role: LabelRole::Secondary, style: LabelStyle::Footnote }
            ProgressIndicator {
                style: ProgressStyle::Bar,
                progress: Progress::Known(Fraction(thousandths.min(1000))),
                common: Common { aria_label: Some(label), ..Common::default() },
            }
        }
    }
}
