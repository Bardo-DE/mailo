//! An account tile's right-click menu: Search…; Sync Now; Sign In Again… while the account waits for one,
//! and always for one that signs in in the browser; Remove from This Space, which may leave it in no Space; and Account Settings…. The All
//! tile's menu is Sync Now, for every account the Space shows. What the rows are is data
//! ([`items`]); [`TileMenu`] draws them at the press and does the pick.

use crate::ui::reauth::Reauth;
use dioxus::prelude::*;
use mail_domain::{AccountId, AuthPlan};
use mail_ui_kit::fetching::Fetching;
use mail_ui_kit::space::{Handle, Member, with_member};
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::host::measure::Anchor;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// What a row of the menu asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    Search,
    SyncNow,
    SignInAgain,
    RemoveFromSpace,
    Settings,
}

/// What the menu knows of the tile's account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Standing {
    /// It waits for a sign-in.
    pub signed_out: bool,
    /// It signs in in the browser, where signing in again can grant what was not granted.
    pub in_browser: bool,
    /// A search can name it: it has an address, which local folders do not.
    pub searched: bool,
}

/// The rows for a tile: the All tile's (`None`) or an account's.
pub(super) fn items(standing: Option<Standing>) -> Vec<MenuItem<Pick>> {
    let sync = MenuItem::new(Pick::SyncNow, copy::menus::SYNC_NOW)
        .with_image(MenuImage::Icon(Icon::Refresh));
    let Some(standing) = standing else {
        return vec![sync];
    };
    let search = MenuItem::new(Pick::Search, copy::menus::SEARCH_FOR)
        .with_image(MenuImage::Icon(Icon::Search));
    let mut rows = vec![sync];
    if standing.searched {
        rows.insert(0, search);
    }
    if standing.signed_out || standing.in_browser {
        rows.push(
            MenuItem::new(Pick::SignInAgain, copy::menus::SIGN_IN_AGAIN)
                .with_image(MenuImage::Icon(Icon::Key)),
        );
    }
    rows.push(MenuItem::Separator);
    rows.push(MenuItem::new(
        Pick::RemoveFromSpace,
        copy::menus::REMOVE_FROM_SPACE,
    ));
    rows.push(MenuItem::Separator);
    rows.push(
        MenuItem::new(Pick::Settings, copy::menus::ACCOUNT_SETTINGS)
            .with_image(MenuImage::Icon(Icon::Settings)),
    );
    rows
}

/// The menu a right click on a tile opens, at `at`: `account` is the tile's (`None` for All).
#[component]
pub(super) fn TileMenu(
    shell: Signal<Shell>,
    handle: Handle,
    account: Option<AccountId>,
    at: Point,
    onclose: EventHandler<()>,
) -> Element {
    let rows = mail_ui_kit::data::use_account_rows();
    let row = account
        .as_ref()
        .and_then(|id| rows.read().iter().find(|row| row.id == *id).cloned());
    let standing = account.as_ref().map(|id| {
        let signed_out = try_consume_context::<Fetching>()
            .is_some_and(|fetching| fetching.needs().iter().any(|(need, _)| need == id));
        let in_browser = row
            .as_ref()
            .is_some_and(|row| matches!(row.plan.auth, AuthPlan::OAuth { .. }));
        Standing {
            signed_out,
            in_browser,
            searched: shell.read().accounts.iter().any(|(_, known)| known == id),
        }
    });
    // Whom to sign in from here: one that waits is asked about in the dialog instead.
    let healthy = row
        .filter(|_| standing.is_some_and(|standing| !standing.signed_out))
        .map(|row| row.address);
    rsx! {
        Menu::<Pick> {
            placement: MenuPlacement::Context,
            anchor: Anchor::Point(at),
            items: items(standing),
            dim_unavailable: true,
            common: Common { aria_label: Some(copy::aria::ACCOUNT_MENU.to_owned()), ..Common::default() },
            onpick: move |pick: Pick| {
                onclose.call(());
                match (&pick, &healthy) {
                    (Pick::SignInAgain, Some(address)) => {
                        crate::ui::add_account::again(address.clone());
                    }
                    _ => picked(pick, shell, handle, account.clone()),
                }
            },
            onclose: move |()| onclose.call(()),
        }
    }
}

/// Do what `pick` asks of `account`'s tile (`None` for All).
fn picked(pick: Pick, mut shell: Signal<Shell>, handle: Handle, account: Option<AccountId>) {
    match (pick, account) {
        (Pick::SyncNow, None) => mail_ui_kit::fetching::sync_now(&shell.peek()),
        (Pick::Search, Some(id)) => {
            let term = {
                let shell = shell.peek();
                let mut accounts = shell.accounts.iter();
                accounts
                    .find(|(_, known)| *known == id)
                    .map(|(address, _)| mail_ui_kit::quick::account_term(address))
            };
            if let Some(term) = term {
                mail_ui_kit::summon::summon_for(shell, &term);
            }
        }
        (Pick::SyncNow, Some(id)) => mail_ui_kit::fetching::sync_account(id),
        (Pick::SignInAgain, Some(id)) => {
            if let Some(reauth) = try_consume_context::<Reauth>() {
                reauth.ask_again(&[id]);
            }
        }
        (Pick::RemoveFromSpace, Some(id)) => {
            let current = handle.spaces().peek().current().id;
            handle.apply(current, |space| {
                space.payload.accounts =
                    with_member(&space.payload.accounts, id.clone(), Member::Out);
            });
            // A tile pressed to narrow the list to it narrows nothing once it is gone.
            if shell.peek().shown.pressed() == Some(&id) {
                shell.write().choose_account(None);
            }
        }
        (Pick::Settings, Some(id)) => mail_ui_kit::settings_at::open_account(id),
        (_, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{Pick, Standing, items};
    use ui_components::components::menus::item::item::MenuItem;
    use ui_components::prelude::Availability;

    /// Each row's pick and whether it can be picked, a separator as `None`.
    fn rows(standing: Option<Standing>) -> Vec<Option<(Pick, bool)>> {
        items(standing)
            .into_iter()
            .map(|item| match item {
                MenuItem::Item {
                    value,
                    availability,
                    ..
                } => Some((value, availability == Availability::Enabled)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_tile_s_menu_offers_what_its_account_can_do() {
        use Pick::*;
        let cases = [
            (None, vec![Some((SyncNow, true))]),
            (
                Some(Standing {
                    signed_out: false,
                    in_browser: false,
                    searched: true,
                }),
                vec![
                    Some((Search, true)),
                    Some((SyncNow, true)),
                    None,
                    Some((RemoveFromSpace, true)),
                    None,
                    Some((Settings, true)),
                ],
            ),
            (
                Some(Standing {
                    signed_out: false,
                    in_browser: true,
                    searched: true,
                }),
                vec![
                    Some((Search, true)),
                    Some((SyncNow, true)),
                    Some((SignInAgain, true)),
                    None,
                    Some((RemoveFromSpace, true)),
                    None,
                    Some((Settings, true)),
                ],
            ),
            (
                Some(Standing {
                    signed_out: true,
                    in_browser: false,
                    searched: true,
                }),
                vec![
                    Some((Search, true)),
                    Some((SyncNow, true)),
                    Some((SignInAgain, true)),
                    None,
                    Some((RemoveFromSpace, true)),
                    None,
                    Some((Settings, true)),
                ],
            ),
        ];
        for (standing, want) in cases {
            assert_eq!(rows(standing), want, "{standing:?}");
        }
    }
}
