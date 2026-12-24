//! A download that knows how much there is: its bar, across the list's top under the toolbar.
//!
//! What the accounts in view are doing is said by the sync mark at the sidebar's foot, in its
//! tip, with a dot when something is wrong; the list's header holds its title and its tools and
//! no words about syncing. A count is the one thing drawn here as well, because it is the list
//! it is filling. A component of its own, so a tick of the clock draws the bar and not the list.

use crate::list::css;
use dioxus::prelude::*;
use mail_ui_kit::fetching::use_status;
use mail_ui_kit::pending::Meter;
use mail_ui_kit::view::Shell;
use mail_ui_model::fetching::status::thousandths;

#[component]
pub fn ListProgress(shell: Signal<Shell>) -> Element {
    let Some(line) = use_status(shell) else {
        return rsx! {};
    };
    let Some((done, of)) = line.progress else {
        return rsx! {};
    };
    rsx! {
        div { class: css::list_progress,
            Meter { label: line.text, thousandths: thousandths(done, of) }
        }
    }
}
