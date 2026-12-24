//! What the list holds while an account's first mail is on its way: rows in outline, each the
//! height and spacing of a row of mail, so the pane reads as "coming" and not as "empty" and
//! nothing moves when the mail arrives. The counted download's bar across the list's
//! top says how far it has got.

use crate::list::css;
use dioxus::prelude::*;
use mail_ui_kit::widgets::thread_height::{ThreadLines, thread_card_height};
use ui_components::components::overlays::skeleton::Skeleton;

/// How many placeholder rows fill the pane: more than a pane shows.
const ROWS: usize = 8;

/// The outlines, of rows that draw `lines` lines: the sender, the subject and, with three, a
/// snippet.
#[component]
pub fn FirstSyncRows(lines: ThreadLines) -> Element {
    let height = thread_card_height(lines).0;
    rsx! {
        div { class: css::outline_rows, "aria-busy": "true", "aria-hidden": "true",
            for n in 0..ROWS {
                div { key: "{n}", class: css::outline_row, "data-outline": "row", style: "height:{height}px",
                    div { class: css::outline_name, Skeleton {} }
                    div { class: css::outline_subject, Skeleton {} }
                    if lines == ThreadLines::Three {
                        div { class: css::outline_snippet, Skeleton {} }
                    }
                }
            }
        }
    }
}
