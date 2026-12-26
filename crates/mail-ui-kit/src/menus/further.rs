//! The further menu a conversation's action opened, drawn by whatever opened it: the row, against
//! the point its menu stood at, or the reader, against its ⋯. Which one is open, and over which
//! conversation, is [`Shell::further`]; every way out of a menu clears it.

use super::redirect::RedirectMenu;
use super::{LabelMenu, RemindMenu, SnoozeMenu};
use crate::move_to::{Gesture, MoveMenu};
use crate::view::{Further, Opened, Shell};
use dioxus::prelude::*;
use mail_domain::{On, ThreadSummary};
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;

/// The further menu open over `on`, which `summary` sums up, when `opened` is where it was asked for.
#[component]
pub fn FurtherMenus(
    on: On,
    summary: ThreadSummary,
    opened: Opened,
    shell: Signal<Shell>,
    /// The opener's box, which the menu hangs from until `placed` is known.
    anchor: Option<MountedRef>,
    /// Where the menu that asked for it stood, which wins over `anchor`.
    #[props(default)]
    placed: Option<Rect>,
) -> Element {
    let Some(menu) = shell
        .read()
        .further
        .filter(|menu| menu.on == on && menu.opened == opened)
    else {
        return rsx! {};
    };
    match menu.further {
        Further::Snooze => rsx! {
            SnoozeMenu { on, shell, anchor, placed }
        },
        Further::Remind => rsx! {
            RemindMenu { on, shell, anchor, placed }
        },
        Further::Label => rsx! {
            LabelMenu { on, summary, shell, anchor, placed }
        },
        Further::Redirect => rsx! {
            RedirectMenu { on, shell, anchor, placed }
        },
        Further::Move => rsx! {
            MoveMenu {
                on,
                shell,
                anchor,
                placed,
                on_close: move |_| shell.write().further = None,
            }
        },
        Further::Copy => rsx! {
            MoveMenu {
                on,
                shell,
                anchor,
                placed,
                gesture: Gesture::Copy,
                on_close: move |_| shell.write().further = None,
            }
        },
    }
}
