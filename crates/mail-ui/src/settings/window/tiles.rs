//! The accounts at the head of Settings' sidebar, as tiles, as they are at the head of the main
//! window's: the one pressed is the account the per-account pages under them are of.
//!
//! The pages are always all listed. While a page of mailo's as a whole is shown the tiles stand
//! back ([`super::page::Covers`]), and a press on one opens that account's own page; on a page of
//! an account's it turns the page to that account.
//!
//! Which account that is lives in one place, the window's `Shell` (`settings_account`), and
//! [`OfAccount`] is how a page reads it: the page is built anew for each account, so nothing typed or
//! read for one is ever drawn for another.

use super::adding::{NoAccounts, use_adding};
use super::page::Covers;
use super::{shown, turn};
use crate::settings::css;
use crate::settings::unsaved::leave;
use dioxus::prelude::*;
use mail_core::client::provider::provider;
use mail_domain::AccountId;
use mail_ui_kit::account_face::account_face;
use mail_ui_kit::data::AccountRow;
use mail_ui_kit::view::{AccountAt, PageId, RulesAt, Shell, SignaturesAt};
use mail_ui_kit::widgets::pin_tiles::{PinAdd, PinItem, PinTiles};
use mail_ui_model::copy;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// The account of `rows` that Settings is on: the one asked for, else the first.
fn picked<'a>(rows: &'a [AccountRow], asked: Option<&AccountId>) -> Option<&'a AccountRow> {
    asked
        .and_then(|asked| rows.iter().find(|row| row.id == *asked))
        .or(rows.first())
}

/// The account Settings is on, once the accounts are read.
pub(super) fn on(shell: Signal<Shell>, rows: &[AccountRow]) -> Option<AccountId> {
    picked(rows, shell.read().settings_account.as_ref()).map(|row| row.id.clone())
}

/// The tiles, and under them the name of the one the pages are of.
#[component]
pub fn AccountTiles(shell: Signal<Shell>) -> Element {
    let rows_of = mail_ui_kit::data::use_account_rows();
    let adding = use_adding();
    let rows = rows_of.read();
    let current = picked(&rows, shell.read().settings_account.as_ref()).cloned();
    let on = current.as_ref().map(|row| row.id.clone());
    use_settled(shell, rows_of);
    let dimmed = shown(shell).covers() == Covers::Mailo;
    let items: Vec<PinItem<AccountId>> = rows
        .iter()
        .map(|row| {
            let via = (!row.is_local()).then(|| provider(&row.plan));
            let paused = row.syncing == mail_core::client::Syncing::Paused;
            let (face, mark) = account_face(&row.shown(), &row.told(), via, paused);
            PinItem::new(row.id.clone(), face).mark(mark)
        })
        .collect();
    rsx! {
        PinTiles::<AccountId> {
            label: copy::titles::ACCOUNTS,
            items,
            selected: on.clone(),
            dimmed,
            add: PinAdd {
                label: copy::aria::ADD_ACCOUNT.to_owned(),
                hint: Some(copy::tooltips::ADD_ACCOUNT.to_owned()),
                onadd: EventHandler::new(move |()| adding.start()),
            },
            onpick: move |account: AccountId| pick(shell, on.as_ref(), account),
            common: Common { mounted: Some(adding.mounted()), ..Common::default() },
        }
        if let Some(row) = current {
            div { class: css::account_picked, "data-dimmed": dimmed.then_some("true"), {row.shown()} }
        }
        {adding.menu()}
    }
}

/// Close the rule's, the signature's or the Advanced page open when the account Settings is on goes, removed here or
/// elsewhere: what was open was its, and the pages turn to another account's. Turning to another account
/// closes them itself ([`turn_to`]), before it opens a page of that one's.
fn use_settled(mut shell: Signal<Shell>, rows: Memo<Vec<AccountRow>>) {
    let mut last = use_hook(|| CopyValue::new(None::<AccountId>));
    use_effect(move || {
        let on =
            picked(&rows.read(), shell.read().settings_account.as_ref()).map(|row| row.id.clone());
        let gone = last
            .replace(on)
            .is_some_and(|before| !rows.read().iter().any(|row| row.id == before));
        if gone {
            let mut write = shell.write();
            write.rules_pane = PanePath::new(RulesAt::List);
            write.signatures_pane = PanePath::new(SignaturesAt::List);
            write.account_pane = PanePath::new(AccountAt::Everyday);
        }
    });
}

/// Turn to `account`: the page shown when it is of an account, else the account's own. A page
/// holding unsaved changes asks first, except when the page is already `on`'s: a press on its
/// tile then goes nowhere, and there is nothing to leave.
fn pick(shell: Signal<Shell>, on: Option<&AccountId>, account: AccountId) {
    if on == Some(&account) && shown(shell).covers() == Covers::Account {
        return;
    }
    leave(move || {
        let page = shown(shell);
        let page = match page.covers() {
            Covers::Account => page.id(),
            Covers::Mailo => PageId::ACCOUNT,
        };
        turn_to(shell, account.clone(), page);
    });
}

/// Show `page` of `account`, once nothing is in the way.
pub(super) fn turn_to(mut shell: Signal<Shell>, account: AccountId, page: PageId) {
    turn(shell, page);
    shell.write().settings_account = Some(account);
}

/// What a per-account page draws of the account Settings is on: `draw` with its row, built anew
/// for another account; Add Account… while there is none, and nothing until the accounts are
/// read.
#[component]
pub fn OfAccount(shell: Signal<Shell>, draw: Callback<AccountRow, Element>) -> Element {
    let every = mail_ui_kit::live::use_live(|| mail_core::client::query::Accounts);
    let rows = mail_ui_kit::data::use_account_rows();
    let known = every.read().value().is_some();
    let row = picked(&rows.read(), shell.read().settings_account.as_ref()).cloned();
    let none = known && row.is_none();
    rsx! {
        // A list of the one, because only a list's items are told apart by their keys.
        for row in row {
            Drawn { key: "{row.id}", row, draw }
        }
        if none {
            Form {
                FormSection { NoAccounts {} }
            }
        }
    }
}

#[component]
fn Drawn(row: AccountRow, draw: Callback<AccountRow, Element>) -> Element {
    draw.call(row)
}

/// A per-account page with no page of its own over it: `title` over what `draw` draws. `id` is
/// its element's.
#[component]
pub fn AccountPane(
    shell: Signal<Shell>,
    id: &'static str,
    title: &'static str,
    draw: Callback<AccountRow, Element>,
) -> Element {
    let named = use_callback(move |()| title.to_owned());
    let page = use_callback(move |()| rsx! { OfAccount { shell, draw } });
    rsx! {
        PaneStack::<()> {
            path: PanePath::new(()),
            title: named,
            page,
            common: Common { id: Some(id.to_owned()), ..Common::default() },
        }
    }
}
