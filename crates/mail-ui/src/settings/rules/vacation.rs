//! Settings' Vacation Reply: a pane of two levels, as Spaces is. Its root lists each account with
//! a server ([`crate::settings::window::account_list`]) by its provider's mark and its address, with
//! whether its reply is on; a row pushes that account's reply ([`AwayPage`]) as a page of its own,
//! its back button the way home. An account whose server cannot send a reply is listed all the
//! same, saying so, and its page's switch is greyed.

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::{AccountId, DateRange};
use mail_logic::when::HourCycle;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use super::away::AwayPage;
use super::server::reach_away;
use super::{Said, push_away};
use crate::settings::unsaved::leave;
use crate::settings::window::account_list::{self, AccountList};
use mail_ui_kit::common::Told;
use mail_ui_kit::data::{AccountRow, use_account_rows};
use mail_ui_kit::menus::when_words;
use mail_ui_kit::view::{Shell, VacationAt};
use mail_ui_model::copy;

/// The stack's element id: its back buttons are `vacation-pane-back-root` and `-detail`.
const STACK: &str = "vacation-pane";

/// The element id of the row that pushes `at`, where the keyboard goes back to.
fn row_id(at: &VacationAt) -> Option<String> {
    match at {
        VacationAt::List => None,
        VacationAt::Account(id) => Some(account_list::row_id(STACK, id)),
    }
}

/// Back to the accounts; a reply with unsaved changes asks first.
pub fn back(shell: Signal<Shell>) {
    leave(move || {
        let mut shell = shell;
        let back = shell.peek().vacation_pane.popped();
        shell.write().vacation_pane = back;
    });
}

/// The accounts a reply can be looked at on: every one with a server, whether or not it can send
/// one.
fn replying(rows: &[AccountRow]) -> Vec<AccountRow> {
    rows.iter().filter(|row| !row.is_local()).cloned().collect()
}

/// The pane: the accounts at its root, one account's reply over them.
#[component]
pub fn VacationPage(shell: Signal<Shell>) -> Element {
    let all = use_account_rows();
    let unpushed: Said = use_signal(|| None);
    // Bumped by every reply kept, so the list says it again.
    let mut changed = use_signal(|| 0u64);
    let pushed = use_callback(move |row: AccountRow| {
        changed += 1;
        push_away(row, unpushed);
    });
    let path = shell.read().vacation_pane.clone();
    let title = use_callback(move |at: VacationAt| match at {
        VacationAt::List => copy::titles::VACATION_REPLY.to_owned(),
        VacationAt::Account(id) => replying(&all.read())
            .iter()
            .find(|row| row.id == id)
            .map_or_else(
                || copy::titles::VACATION_REPLY.to_owned(),
                AccountRow::shown,
            ),
    });
    let page = use_callback(move |at: VacationAt| match at {
        VacationAt::List => rsx! { VacationList { shell } },
        VacationAt::Account(id) => match replying(&all.read()).into_iter().find(|row| row.id == id)
        {
            // Read again for another account.
            Some(row) => rsx! { AwayPage { key: "{row.id}", row, pushed } },
            None => rsx! {},
        },
    });
    let opener = use_callback(|at: VacationAt| row_id(&at));
    rsx! {
        PaneStack::<VacationAt> {
            path,
            title,
            page,
            opener: Some(opener),
            on_back: move |()| back(shell),
            common: Common { id: Some(STACK.to_owned()), ..Common::default() },
        }
        Told { title: copy::titles::NOT_ON_SERVER, said: unpushed }
    }
}

/// The root: each account, and whether its reply is on.
#[component]
fn VacationList(shell: Signal<Shell>) -> Element {
    let all = use_account_rows();
    // A reply kept, here or anywhere, moves the store.
    let read = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(
            mail_core::client::Watch::RULES | mail_core::client::Watch::ACCOUNTS,
        );
        let rows = replying(&all.read());
        let client = mail_ui_kit::live::client();
        let now = jiff::Timestamp::now();
        let clock = mail_ui_kit::clock::hours();
        async move {
            let mut statuses: Vec<(AccountId, String)> = Vec::new();
            for row in &rows {
                statuses.push((row.id.clone(), status(&client, row, now, clock).await));
            }
            statuses
        }
    });
    let rows = replying(&all.read());
    // Said once read: a row is listed meanwhile, with nothing after its name.
    let statuses: Vec<(AccountId, String)> = read.read().clone().unwrap_or_default();
    rsx! {
        AccountList {
            pane: STACK,
            label: copy::titles::VACATION_REPLY,
            rows,
            statuses,
            onopen: move |id: AccountId| {
                let mut shell = shell;
                shell.write().vacation_pane = PanePath::new(VacationAt::List).pushed(VacationAt::Account(id));
            },
        }
    }
}

/// What an account's row says of its reply: off, on, on until or from a time, ended, or that its
/// server cannot send one.
async fn status(
    client: &Client,
    row: &AccountRow,
    now: jiff::Timestamp,
    clock: HourCycle,
) -> String {
    use copy::status::vacation as words;
    if reach_away(&row.plan).is_err() {
        return words::UNAVAILABLE.to_owned();
    }
    // A reply the client cannot read is not known to be off.
    let kept = match client.stored().vacation(row.id.clone()).await {
        Ok(Some(kept)) => kept,
        Ok(None) => return words::OFF.to_owned(),
        Err(_) => return words::UNAVAILABLE.to_owned(),
    };
    let at = |t| when_words(t, now, &jiff::tz::TimeZone::system(), clock);
    let DateRange { from, to } = kept.during;
    if kept.active_at(now) {
        return to.map_or_else(|| words::ON.to_owned(), |end| words::until(&at(end)));
    }
    // Not on: it has ended, or has not started.
    match from {
        Some(start) if to.is_none_or(|end| end > now) => words::from(&at(start)),
        _ => words::ENDED.to_owned(),
    }
}
