//! What the From menu offers: every address an account sends as, its aliases too, and never
//! local folders, which send nothing.

use super::render::window_with;
use crate::compose::composer::page::Float;
use dioxus::prelude::WritableExt as _;

#[tokio::test]
async fn the_from_menu_does_not_offer_local_folders() {
    let mut offered = Vec::new();
    let (markup, _root) = window_with(async |mut page, store| {
        mail_core::client::testing::core::account::local(store, jiff::Timestamp::now())
            .await
            .unwrap_or_else(|why| panic!("local folders: {why}"));
        offered = mail_ui_kit::data::account_rows(&crate::ui::fixtures::client(store))
            .await
            .into_iter()
            .map(|row| (row.is_local(), row.address))
            .map(|(local, address)| (address, local))
            .collect();
        page.write().float = Float::From;
    })
    .await;
    assert!(
        markup.contains("Send from"),
        "the menu did not open: {markup}"
    );
    assert!(offered.iter().any(|(_, local)| *local), "no local account");
    for (address, local) in offered {
        let listed = markup.contains(&format!(">{address}<"));
        assert_eq!(listed, !local, "{address} listed: {listed}");
    }
}

/// An alias is somewhere to send from: the From menu offers it beside every account's own
/// address.
#[tokio::test]
async fn the_from_menu_offers_each_alias_beside_the_accounts_own_addresses() {
    const ALIAS: &str = "press@work.example";
    let mut own = Vec::new();
    let (markup, _root) = window_with(async |mut page, store| {
        own = mail_ui_kit::data::account_rows(&crate::ui::fixtures::client(store))
            .await
            .into_iter()
            .filter(|row| !row.is_local())
            .map(|row| (row.id, row.address))
            .collect();
        mail_core::client::testing::core::identity::add_alias(
            store,
            own[0].0.clone(),
            &mail_domain::account::Typed {
                name: "The Press Desk".to_owned(),
                email: ALIAS.to_owned(),
                reply_to: String::new(),
            },
        )
        .await
        .unwrap_or_else(|why| panic!("the alias: {why}"));
        page.write().float = Float::From;
    })
    .await;
    for address in own
        .iter()
        .map(|(_, address)| address.as_str())
        .chain([ALIAS])
    {
        assert!(
            markup.contains(&format!(">{address}<")),
            "{address} is not offered: {markup}"
        );
    }
}
