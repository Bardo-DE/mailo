//! The "+" after a Space's account tiles: the accounts this computer has that the Space does not
//! show yet, to bring one in, and Add Account… for one it does not have at all.
//!
//! A Space that shows every account there is has nothing to bring in, and its "+" goes straight
//! to adding a new one.

use mail_core::client::provider::icon::Loaded;
use mail_domain::AccountId;
use mail_ui_kit::data::AccountRow;
use mail_ui_kit::provider_chip::account_image;
use mail_ui_model::copy;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::prelude::{Icon, MenuImage};

/// What pressing "+" does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Plus {
    /// Nothing to bring in: add a new account.
    AddNew,
    /// These accounts can join; the menu offers them first.
    Offer(Vec<AccountRow>),
}

/// What "+" does for a Space showing `shown`, given every account.
pub(super) fn plus(shown: &[AccountId], accounts: &[AccountRow]) -> Plus {
    let outside: Vec<AccountRow> = accounts
        .iter()
        .filter(|row| !shown.contains(&row.id))
        .cloned()
        .collect();
    if outside.is_empty() {
        Plus::AddNew
    } else {
        Plus::Offer(outside)
    }
}

/// A pick in the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Pick {
    /// Show this account in the Space.
    Join(AccountId),
    /// Add Account….
    New,
}

/// The menu's rows: each account that can join, by its provider's picture among `icons`, then Add
/// Account….
pub(super) fn items(outside: &[AccountRow], icons: &Loaded) -> Vec<MenuItem<Pick>> {
    std::iter::once(MenuItem::Header(copy::titles::ADD_TO_SPACE.to_owned()))
        .chain(outside.iter().map(|row| {
            MenuItem::new(Pick::Join(row.id.clone()), row.shown())
                .with_image(account_image(icons, row))
        }))
        .chain([
            MenuItem::Separator,
            MenuItem::new(Pick::New, copy::menus::ADD_ACCOUNT)
                .with_image(MenuImage::Icon(Icon::Plus)),
        ])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Pick, Plus, items, plus};
    use mail_core::client::Syncing;
    use mail_core::client::provider::icon::Loaded;
    use mail_core::client::testing::seed;
    use mail_domain::AccountId;
    use mail_ui_kit::data::AccountRow;
    use ui_components::components::menus::item::item::MenuItem;
    use uuid::Uuid;

    fn id(n: u128) -> AccountId {
        mail_domain::id::account_id_from_uuid(Uuid::from_u128(n))
    }

    fn account(n: u128) -> AccountRow {
        let address = format!("a{n}@example.test");
        AccountRow {
            id: id(n),
            plan: seed::plan(&address),
            address,
            description: None,
            syncing: Syncing::default(),
        }
    }

    fn ids(ns: &[u128]) -> Vec<AccountId> {
        ns.iter().map(|n| id(*n)).collect()
    }

    #[test]
    fn plus_offers_the_accounts_the_space_does_not_show() {
        let all = [account(1), account(2), account(3)];
        // (the Space's accounts, what "+" does)
        let cases = [
            (ids(&[1, 2, 3]), Plus::AddNew),
            (ids(&[1]), Plus::Offer(vec![account(2), account(3)])),
            (ids(&[]), Plus::Offer(all.to_vec())),
        ];
        for (shown, expect) in cases {
            assert_eq!(plus(&shown, &all), expect, "{shown:?}");
        }
    }

    /// Each has its provider's picture, and Add Account… stands apart, last.
    #[test]
    fn the_menu_lists_them_then_add_account() {
        let rows = items(&[account(2), account(3)], &Loaded::default());
        let picks: Vec<(Pick, &str)> = rows
            .iter()
            .filter_map(|row| match row {
                MenuItem::Item {
                    value,
                    title,
                    image: Some(_),
                    ..
                } => Some((value.clone(), title.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            picks,
            [
                (Pick::Join(id(2)), "a2@example.test"),
                (Pick::Join(id(3)), "a3@example.test"),
                (Pick::New, mail_ui_model::copy::menus::ADD_ACCOUNT),
            ]
        );
    }
}
