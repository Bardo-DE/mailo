//! Settings' Vacation Reply: the reply of the account Settings is on
//! ([`crate::settings::window::tiles`]). One whose server cannot send a reply has its switch greyed.

use dioxus::prelude::*;

use super::away::{AwayPage, Keeping, keep};
use super::{Said, push_away};
use crate::settings::window::tiles::AccountPane;
use mail_ui_kit::common::Told;
use mail_ui_kit::data::AccountRow;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;

/// The element id of the page's pane.
const PANE: &str = "vacation-pane";

/// The page: the account's reply.
#[component]
pub fn VacationPage(shell: Signal<Shell>) -> Element {
    let unpushed: Said = use_signal(|| None);
    let pushed = use_callback(move |row: AccountRow| push_away(row, unpushed));
    // A reply kept here that could not be, once its form is gone.
    let unkept: Said = use_signal(|| None);
    let keeps = use_callback(move |keeping: Keeping| keep(keeping, pushed, unkept));
    let draw = use_callback(move |row: AccountRow| rsx! { AwayPage { row, keep: keeps } });
    rsx! {
        AccountPane { shell, id: PANE, title: copy::titles::VACATION_REPLY, draw }
        Told { title: copy::titles::NOT_SAVED, said: unkept }
        Told { title: copy::titles::NOT_ON_SERVER, said: unpushed }
    }
}
