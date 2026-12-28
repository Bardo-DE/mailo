//! Push relay on an account's page in Settings: shown for a Microsoft 365 account that reads
//! through Graph and for no other, kept when Return is pressed, and refused under the field, which
//! is marked invalid, for an address that cannot be a relay's. Against the fixture's store only:
//! nothing is registered or subscribed from a page.

use crate::ui::fixtures::{Work, chord, type_into, work};
use crate::ui::settings_tests::window::settled;
use dioxus::html::Modifiers;
use mail_core::client::testing::core::sync::graph_push;
use mail_core::client::testing::seed;
use mail_domain::AccountId;
use mail_domain::Incoming;
use mail_ui_kit::data::account_rows;
use mail_ui_model::copy::errors::{RELAY_EXTRAS, RELAY_NOT_HTTPS};
use mail_ui_model::copy::fields::account::{PUSH_RELAY, PUSH_RELAY_EXAMPLE};

const ADDRESS: &str = "poh@acme.example";

async fn account(built: &Work) -> AccountId {
    account_rows(&crate::ui::fixtures::client(&built.store))
        .await
        .into_iter()
        .find(|row| row.address == ADDRESS)
        .map(|row| row.id)
        .unwrap_or_else(|| panic!("the fixture has no {ADDRESS}"))
}

/// The fixture's account, reading through Graph.
async fn through_graph(built: &Work) -> AccountId {
    let row = account_rows(&crate::ui::fixtures::client(&built.store))
        .await
        .into_iter()
        .find(|row| row.address == ADDRESS)
        .unwrap_or_else(|| panic!("the fixture has no {ADDRESS}"));
    let mut plan = row.plan;
    plan.incoming = Incoming::Graph;
    seed::add_planned(&built.store, &row.id, &plan, None).await;
    row.id
}

/// The relay the store holds for `id`.
async fn relay(built: &Work, id: &AccountId) -> Option<String> {
    mail_core::client::testing::in_read!(built.store, |read| graph_push::relay(&mut read, id).await)
}

#[tokio::test]
async fn only_an_account_that_reads_through_graph_has_a_push_relay() {
    let built = work().await;
    let (dom, _) = crate::ui::settings_tests::account::advanced(&built).await;
    let page = dioxus_ssr::render(&dom);
    assert!(!page.contains(PUSH_RELAY), "{page}");

    through_graph(&built).await;
    let (dom, _) = crate::ui::settings_tests::account::advanced(&built).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(PUSH_RELAY), "{page}");
}

#[tokio::test]
async fn a_relay_is_kept_on_return_and_one_that_cannot_be_is_refused() {
    let built = work().await;
    let id = through_graph(&built).await;
    assert_eq!(account(&built).await, id);
    let (mut dom, seen) = crate::ui::settings_tests::account::advanced(&built).await;
    let field = seen.one("aria-placeholder", PUSH_RELAY_EXAMPLE);

    type_into(&mut dom, field, "https://relay.example.test/");
    chord(&mut dom, "Enter", Modifiers::empty(), field);
    settled(&mut dom).await;
    assert_eq!(
        relay(&built, &id).await.as_deref(),
        Some("https://relay.example.test")
    );

    // Not HTTPS: said under the field, which is marked invalid, and what was kept stays.
    type_into(&mut dom, field, "http://relay.example.test");
    let seen = chord(&mut dom, "Enter", Modifiers::empty(), field).merge(settled(&mut dom).await);
    assert_eq!(seen.all("aria-invalid", "true"), [field]);
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(RELAY_NOT_HTTPS),
        "the refusal is not said: {page}"
    );
    assert!(
        !page.contains(mail_ui_model::copy::titles::NOT_SAVED),
        "said in a dialog: {page}"
    );
    assert_eq!(
        relay(&built, &id).await.as_deref(),
        Some("https://relay.example.test")
    );

    // Each refusal in its own words.
    type_into(&mut dom, field, "https://relay.example.test/?a=b");
    chord(&mut dom, "Enter", Modifiers::empty(), field);
    settled(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(RELAY_EXTRAS), "{page}");

    // Typing again takes the mark away.
    // (A valid field carries no `aria-invalid` at all, so the page is looked at, not the writes.)
    type_into(&mut dom, field, "https://relay.example.test/a");
    settled(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(!page.contains("aria-invalid"), "{page}");

    // Emptied: polled again.
    type_into(&mut dom, field, "");
    chord(&mut dom, "Enter", Modifiers::empty(), field);
    settled(&mut dom).await;
    assert_eq!(relay(&built, &id).await, None);
}
