//! The Space's menu (`mail_ui_kit::spaces`), with mail's Accounts ▸ in its slot.
//!
//! Appearance, New Space and Delete are its own; Edit Space… opens the Space's page in Settings
//! (`settings_window::open_space`), where its name, colour, theme and accounts are. Accounts
//! lists every account with a check on the ones the Space shows; a pick puts it in or takes it
//! out and leaves the menu open, so several can be switched. Under them is Add Account: a menu
//! of the providers mailo offers, or the window itself where no sign-in can start. Deleting a Space says the mail is not affected, and forgets the Space's
//! Today.

use crate::ui::add_account::{AddPick, picked};
use dioxus::prelude::*;
use mail_core::client::Logged;
use mail_core::client::provider::icon::Loaded;
use mail_domain::AccountId;
use mail_ui_kit::add_account::direct;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::data::{AccountRow, use_account_rows};
use mail_ui_kit::provider_chip;
pub(in crate::ui) use mail_ui_kit::space::toggled;
use mail_ui_kit::space::{Handle, Mail, SpaceId};
use mail_ui_kit::spaces::SpaceMenu;
use mail_ui_kit::today::Today;
use mail_ui_model::copy;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::prelude::{Availability, Check, Icon, MenuImage};

/// A pick in Accounts ▸: an account put in or taken out, or a way to add one.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::ui) enum AccountPick {
    Toggle(AccountId),
    Add(AddPick),
}

/// Accounts ▸ for a Space showing `shown`: one row per account, by its
/// provider's picture among `icons`, checked when the Space shows
/// it, then Add Account. Any account may be put in or taken out: one may be in no Space.
/// `adding` is the add menu, Add Account's submenu; empty, Add Account opens the window.
pub(in crate::ui) fn accounts_menu(
    shown: &[AccountId],
    accounts: &[AccountRow],
    icons: &Loaded,
    adding: Vec<MenuItem<AddPick>>,
) -> Vec<MenuItem<AccountPick>> {
    let mut rows: Vec<MenuItem<AccountPick>> = accounts
        .iter()
        .map(|row| {
            let on = shown.contains(&row.id);
            MenuItem::new(AccountPick::Toggle(row.id.clone()), row.shown())
                .with_image(provider_chip::account_image(icons, row))
                .with_check(if on { Check::On } else { Check::Off })
                .with_keep_open(true)
        })
        .collect();
    if !rows.is_empty() {
        rows.push(MenuItem::Separator);
    }
    rows.push(if adding.is_empty() {
        MenuItem::new(AccountPick::Add(AddPick::List), copy::menus::ADD_ACCOUNT)
            .with_image(MenuImage::Icon(Icon::Plus))
    } else {
        MenuItem::Submenu {
            title: copy::menus::ADD_ACCOUNT_SUBMENU.to_owned(),
            image: Some(MenuImage::Icon(Icon::Plus)),
            availability: Availability::Enabled,
            children: adding
                .into_iter()
                .map(|item| item.map(&AccountPick::Add))
                .collect(),
        }
    });
    vec![MenuItem::Submenu {
        title: copy::menus::ACCOUNTS.to_owned(),
        image: None,
        availability: Availability::Enabled,
        children: rows,
    }]
}

/// The Space's menu, wherever it was opened.
#[component]
pub(in crate::ui) fn MailSpaceMenu(handle: Handle, mut today: Signal<Today>) -> Element {
    let rows = use_account_rows();
    let every = rows.read().clone();
    let extra = handle
        .open()
        .and_then(|open| {
            let held = handle.spaces();
            let spaces = held.read();
            spaces.get(open.space).map(|space| {
                let icons = provider_chip::current();
                let adding = direct::add_menu(&direct::offered(), &icons);
                accounts_menu(&space.payload.accounts, &every, &icons, adding)
            })
        })
        .unwrap_or_default();
    rsx! {
        SpaceMenu::<AccountPick> {
            handle,
            new_payload: move |()| Mail::default(),
            extra,
            on_extra: move |(space, pick): (SpaceId, AccountPick)| match pick {
                AccountPick::Toggle(account) => {
                    handle.apply(space, |one| {
                        one.payload.accounts = toggled(&one.payload.accounts, account);
                    });
                }
                AccountPick::Add(pick) => picked(pick, Some(handle.asker_of(space))),
            },
            on_edit: move |space: SpaceId| mail_ui_kit::settings_at::open_space(space),
            on_deleted: move |space: SpaceId| {
                today.write().drop_space(space);
                if let Some(dirs) = try_consume_context::<WindowDirs>() {
                    mail_ui_kit::today::save(&dirs.state, &today.peek()).or_log("saving the today list");
                }
            },
        }
    }
}

#[cfg(test)]
#[path = "space_menu/tests.rs"]
mod tests;
