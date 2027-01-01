//! What reaches the Add Account window from outside it, and what it leaves behind: a provider
//! picked in another window while it is open, and an add that outlives it.

use super::window::{Asking, reporting};
use super::{Ask, Opened, Wiring, add_account_root, hand_over};
use crate::ui::fixtures::{client, dispatching, empty, rebuild_settled, settle_quiet_seen};
use dioxus::prelude::*;
use mail_ui_kit::need::Needing;
use mail_ui_kit::spaces::Asker;
use mail_ui_model::add_account::flow::{Event, Flow, Mail, Request};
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
/// first window is still told whose sign-in was kept, and the Space that asked is given the account,
/// though another is on screen by then.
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
    let (asked, asker) = main.in_scope(crate::ui::fixtures::opened(), || {
        let asked = spaces.current();
        let asker = spaces.asker();
        let other = spaces.add(mail_ui_kit::space::Mail::default());
        assert_eq!(spaces.current(), other, "the new Space is on screen");
        (asked, asker)
    });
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
    let holding: Vec<_> = main.in_scope(crate::ui::fixtures::opened(), || {
        let held = spaces.spaces();
        let held = held.peek();
        let shows = held.list().iter().filter(|one| one.payload.shows(&account));
        shows.map(|one| one.id).collect()
    });
    assert_eq!(holding, [asked], "only the Space that asked is given it");
}

/// The window already open is for whoever raised it last, until what it does is under way.
#[tokio::test]
async fn the_window_raised_by_another_space_adds_for_that_one() {
    dispatching();
    let (store, _dir) = empty().await;
    let client = client(&store);
    let mut main = VirtualDom::new(crate::ui::app::App).with_root_context(client.clone());
    let _ = rebuild_settled(&mut main).await;
    settle_quiet_seen(&mut main).await;
    let (first, second) = main.in_scope(crate::ui::fixtures::opened(), || {
        let spaces = consume_context::<mail_ui_kit::space::Handle>();
        let first = spaces.asker();
        spaces.add(mail_ui_kit::space::Mail::default());
        (first, spaces.asker())
    });
    assert_ne!(first, second);

    let typed = Flow::new(Arc::default(), None)
        .at(mail_domain::providers::by_id("fastmail").map(|row| &row.id));
    let (typed, _) = typed.update(Event::Address("a".to_owned()), jiff::Timestamp::now());
    assert!(!typed.is_free() && !typed.waits());
    let list = Flow::new(Arc::default(), None);
    let fastmail = mail_domain::providers::by_id("fastmail").map(|row| row.id.clone());
    let raised = |asker: &Asker, provider| Ask {
        asker: Some(asker.clone()),
        provider,
        ..Ask::default()
    };
    // (what the window shows, what it is asked, whether it is the asker's from now on)
    for (name, flow, ask, theirs) in [
        ("the list", &list, raised(&second, None), true),
        ("half typed", &typed, raised(&second, None), true),
        // The form picked does not take the place of what is typed, so neither does its Space.
        (
            "half typed, a form picked",
            &typed,
            raised(&second, fastmail),
            false,
        ),
    ] {
        let asking = Asking::new(Some(first.clone()));
        asking.hear(flow, &ask);
        let now = if theirs { &second } else { &first };
        assert_eq!(asking.now().as_ref(), Some(now), "{name}");
    }
    // Settings is no Space's, and its account is nobody's.
    let asking = Asking::new(Some(first));
    asking.hear(&list, &Ask::default());
    assert_eq!(asking.now(), None);
}
