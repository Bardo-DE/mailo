//! What reaches the Add Account window from outside it, and what it leaves behind: a provider
//! picked in another window while it is open, and an add that outlives it.

use super::window::{Asking, reporting};
use super::{Ask, Opened, Wiring, add_account_root, hand_over};
use crate::ui::fixtures::{client, dispatching, empty, rebuild_settled, settle_quiet_seen};
use dioxus::prelude::*;
use mail_ui_kit::need::Needing;
use mail_ui_model::add_account::flow::{Mail, Request};
use mail_ui_model::add_account::run::Seams;
use std::sync::Arc;
use tokio::sync::Notify;

/// Each pick is the form of the provider named, the last one's in place of the one before.
#[tokio::test]
async fn a_pick_reaches_the_window_already_open() {
    dispatching();
    let (store, _dir) = empty().await;
    let client = client(&store);
    let wiring = Wiring::new(Seams::real(client.clone()), Arc::new(|_| Ok(())));
    let mut dom = VirtualDom::new(add_account_root)
        .with_root_context(client)
        .with_root_context(Opened::new(wiring, None));
    let _ = rebuild_settled(&mut dom).await;
    settle_quiet_seen(&mut dom).await;
    let list = dioxus_ssr::render(&dom);
    assert!(
        list.contains("iCloud") && list.contains("Fastmail"),
        "{list}"
    );

    for (id, shown, other) in [
        ("icloud", "iCloud", "Fastmail"),
        ("fastmail", "Fastmail", "iCloud"),
    ] {
        hand_over(Ask {
            provider: mail_domain::providers::by_id(id).map(|row| row.id.clone()),
            ..Ask::default()
        });
        settle_quiet_seen(&mut dom).await;
        let form = dioxus_ssr::render(&dom);
        assert!(form.contains(shown), "{form}");
        assert!(!form.contains(other), "{form}");
    }
}

/// The window closed while it is adding lets go of the add's future: the add goes on, and the
/// first window is still told whose sign-in was kept, and its Space is given the account.
#[tokio::test]
async fn an_add_the_window_stopped_waiting_for_still_reaches_who_asked_for_it() {
    dispatching();
    let (store, _dir) = empty().await;
    let client = client(&store);
    let mut main = VirtualDom::new(crate::ui::app::App).with_root_context(client.clone());
    let _ = rebuild_settled(&mut main).await;
    settle_quiet_seen(&mut main).await;
    let spaces = main.in_scope(crate::ui::fixtures::opened(), || {
        consume_context::<mail_ui_kit::space::Handle>()
    });
    let asker = main.in_scope(crate::ui::fixtures::opened(), || spaces.asker());
    let now = jiff::Timestamp::now();
    let preset = mail_domain::presets::gmail("ada@gmail.com", now);
    mail_core::client::testing::core::account::add_with_password(
        &store,
        "ada@gmail.com",
        Some(&mail_logic::account::Setup::Discovered(Box::new(
            preset.clone(),
        ))),
        false,
        false,
        now,
        mail_core::client::testing::core::account::Credentials {
            password: None,
            saved: &Default::default(),
            secrets: &mail_core::client::Vault::in_memory(),
            environment: &Default::default(),
            on_url: &|_| {},
            signed: None,
        },
    )
    .await
    .expect("the account is kept");

    let (start, started) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let seams = Seams {
        add: Arc::new({
            let (start, started) = (Arc::clone(&start), Arc::clone(&started));
            move |_| {
                let (start, started) = (Arc::clone(&start), Arc::clone(&started));
                Box::pin(async move {
                    started.notify_one();
                    start.notified().await;
                    Ok(Mail::Working)
                })
            }
        }),
        ..Seams::real(client.clone())
    };
    let needing = Needing::default();
    let mut signed = needing.signed();
    let seams = reporting(
        seams,
        Some(client.clone()),
        Some(needing),
        Asking::new(Some(asker)),
    );
    let waiting = tokio::spawn((seams.add)(Request {
        address: "ada@gmail.com".to_owned(),
        setup: mail_logic::account::Setup::Discovered(Box::new(preset)),
        password: None,
        signed: None,
    }));
    started.notified().await;
    waiting.abort();
    assert!(waiting.await.is_err(), "the caller stopped waiting");

    start.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), signed.changed())
        .await
        .expect("it is said")
        .unwrap();
    assert!(signed.borrow().is_some());

    let account = mail_ui_kit::data::account_rows(&client).await.remove(0).id;
    settle_quiet_seen(&mut main).await;
    let held = main.in_scope(crate::ui::fixtures::opened(), || {
        spaces.spaces().peek().current().payload.shows(&account)
    });
    assert!(
        held,
        "the Space that asked for the account was not given it"
    );
}
