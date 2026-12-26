use super::{Age, candidates};
use crate::ui::app::App;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, PRIMARY, Seen, chord, click, dispatching, pick_named, rebuild_settled,
    settle, settle_until_read, thread_like, work,
};
use dioxus::prelude::*;
use mail_core::client::testing::Store;
use mail_domain::*;
use mail_ui_kit::clock::WallClock;
use mail_ui_kit::space::Scope;
use std::sync::Arc;
use std::time::Duration;

/// The fixture's one read conversation that nobody starred: Sam's notes are read but starred.
const ACCEPTED: &str = "Accepted: Design review, Thursday 14:00";

async fn subjects(store: &Arc<Store>, scope: Scope, age: Age) -> Vec<String> {
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 30);
    candidates(&crate::ui::fixtures::client(store), scope, age, later)
        .await
        .into_iter()
        .map(|summary| summary.subject)
        .collect()
}

async fn in_inbox(store: &Arc<Store>, thread: ThreadId) -> bool {
    crate::ui::fixtures::client(store)
        .stored()
        .thread(thread)
        .await
        .unwrap()
        .summary
        .mailboxes
        .contains(MailboxRole::Inbox)
}

/// Read and old enough is offered; unread, starred, or pinned is not, and neither is anything
/// younger than the age chosen.
#[tokio::test]
async fn only_old_read_conversations_nobody_marked_are_offered() {
    let built = work().await;
    let store = built.store.clone();
    assert_eq!(subjects(&store, Scope::All, Age::OneWeek).await, [ACCEPTED]);
    // Thirty days on, nothing in the fixture is three months old.
    assert!(
        subjects(&store, Scope::All, Age::ThreeMonths)
            .await
            .is_empty()
    );
    let accepted = thread_like(&store, "Accepted").await;
    assert!(
        mail_core::client::testing::core::snooze::pin(&store, accepted, jiff::Timestamp::now())
            .await
            .unwrap_or(false)
    );
    assert!(
        subjects(&store, Scope::All, Age::OneWeek).await.is_empty(),
        "a pinned conversation is offered"
    );
}

/// Another Space's accounts are not tidied.
#[tokio::test]
async fn only_the_spaces_accounts_are_offered() {
    let built = work().await;
    let elsewhere = Scope::Accounts(vec![mail_domain::id::new_account_id()]);
    assert!(
        subjects(&built.store, elsewhere, Age::OneWeek)
            .await
            .is_empty()
    );
}

/// From the sidebar's menu, the sheet counts what its button archives; the button archives
/// exactly that, and ⌘Z brings it back.
#[tokio::test]
async fn the_sheet_archives_what_it_lists_and_undo_restores_it() {
    dispatching();
    let built = work().await;
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 30);
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(WallClock::new(move || later));
    let seen = rebuild_settled(&mut dom).await;
    let accepted = thread_like(&built.store, "Accepted").await;
    let listed: Vec<ThreadId> = candidates(
        &crate::ui::fixtures::client(&built.store),
        Scope::All,
        Age::default(),
        later,
    )
    .await
    .into_iter()
    .map(|summary| summary.id)
    .collect();
    assert_eq!(listed, [accepted]);

    let opened = click(
        &mut dom,
        seen.one("aria-label", mail_ui_model::copy::aria::SIDEBAR_MENU),
    );
    let opened = settle(&mut dom, opened);
    let seen = pick_named(&mut dom, &opened, mail_ui_model::copy::menus::TIDY_UP).await;
    let page = dioxus_ssr::render(&dom);
    let button = mail_ui_model::copy::controls::archive_count(1);
    assert!(
        page.contains(ACCEPTED),
        "the sheet does not name it:\n{page}"
    );
    assert!(
        page.contains(&button),
        "the sheet does not count 1:\n{page}"
    );

    let seen = settle(&mut dom, seen);
    let archive = *seen
        .all("data-answer", "archive")
        .last()
        .unwrap_or_else(|| panic!("no {button:?} button"));
    let clicked = click(&mut dom, archive);
    let _ = settle(&mut dom, clicked);
    // The archive is a chain of store calls the window waits on, which a quiet spell does not span.
    settle_until_read(
        &mut dom,
        &mut Seen::default(),
        Duration::from_millis(80),
        Duration::from_secs(10),
        async |_| !in_inbox(&built.store, accepted).await,
    )
    .await;
    assert!(
        !in_inbox(&built.store, accepted).await,
        "it was not archived"
    );
    for thread in [built.dana, built.sam] {
        assert!(
            in_inbox(&built.store, thread).await,
            "more than it listed went"
        );
    }
    assert!(
        !dioxus_ssr::render(&dom).contains(&button),
        "the sheet stayed open"
    );

    chord(
        &mut dom,
        "z",
        PRIMARY,
        dioxus::core::ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    settle_until_read(
        &mut dom,
        &mut Seen::default(),
        Duration::from_millis(80),
        Duration::from_secs(10),
        async |_| in_inbox(&built.store, accepted).await,
    )
    .await;
    assert!(
        in_inbox(&built.store, accepted).await,
        "undo did not bring it back"
    );
}
