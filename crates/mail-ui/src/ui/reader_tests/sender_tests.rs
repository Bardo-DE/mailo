//! A person's name in the reader's header: what a click and a right click on it offer, and what
//! Edit Contact… there asks for.

use std::sync::Arc;

use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use mail_core::client::contacts::people::Details;
use mail_core::client::testing::Store;
use ui_components::prelude::*;

use crate::reader::sender::PersonName;
use crate::ui::fixtures::{
    Seen, click, dispatching, drain_seen, pick_named, rebuild_into, right_click,
};
use crate::ui::settings_tests::contacts::{HEARD, the_book};
use mail_ui_kit::person::Person;
use mail_ui_model::copy;

/// A sender's name, inside a the UI kit root as the reader has it: the menu floats in its overlay.
#[component]
fn Named() -> Element {
    rsx! {
        Ds {
            appearance: Appearance::default(),
            material: Material::Window,
            stylesheet: ui_components::assembly::ds::Inject::Host,
            PersonName { person: Person { address: HEARD.to_owned(), name: "Dana".to_owned() } }
        }
    }
}

/// The renders after an act, until the dom has nothing left to do.
async fn settled(dom: &mut VirtualDom, mut seen: Seen) -> Seen {
    for _ in 0..40 {
        let quiet = std::time::Duration::from_millis(150);
        if !crate::ui::fixtures::work_within(dom, quiet).await {
            break;
        }
        dom.render_immediate(&mut seen);
    }
    seen.merge(drain_seen(dom))
}

/// Edit Contact… on someone with no card asks for a new card's page filled in with their name
/// and address, and makes nothing ([`crate::ui::settings_tests::contacts_page`] has what that
/// page then does).
#[tokio::test]
async fn edit_contact_from_the_senders_name_asks_for_their_page_and_makes_nothing() {
    use crate::ui::settings_tests::window::Asked;
    use mail_ui_kit::settings_at::{SettingsAt, SettingsWindows};
    dispatching();
    let (store, _dir): (Arc<Store>, _) = the_book().await;
    let client = crate::ui::fixtures::client(&store);
    let asked = Arc::new(Asked::default());
    let mut dom = VirtualDom::new(Named)
        .with_root_context(client.clone())
        .with_root_context(SettingsWindows(asked.clone()));
    let seen = rebuild_into(&mut dom);
    let seen = settled(&mut dom, seen).await;

    let opened = right_click(&mut dom, seen.all("class", "person-name")[0]);
    let opened = settled(&mut dom, opened).await;
    let editing = pick_named(&mut dom, &opened, copy::menus::EDIT_CONTACT).await;
    let mut seen = settled(&mut dom, editing).await;
    // Asked from a task, however long the store takes over it.
    crate::ui::fixtures::settle_until_read(
        &mut dom,
        &mut seen,
        std::time::Duration::from_millis(20),
        crate::ui::fixtures::WAIT_BOUND,
        async |_| !asked.asks().is_empty(),
    )
    .await;
    assert_eq!(
        asked.asks(),
        [Some(SettingsAt::NewCard(Details::of("Dana Okafor", HEARD)))],
        "the book's name over the one the reader was given"
    );
    assert_eq!(client.stored().card_of(HEARD).await.unwrap(), None);
}

/// A click on a name opens their card: their address, then what can be done with them, Edit
/// Contact… among it. Copy Address puts the address on the clipboard and closes the card.
#[tokio::test]
async fn a_click_on_a_name_opens_their_card() {
    use mail_ui_kit::host::{Ask, Recorder};
    dispatching();
    let (store, _dir): (Arc<Store>, _) = the_book().await;
    let recorder = Recorder::default();
    let mut dom = VirtualDom::new(Named)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(recorder.host());
    let seen = rebuild_into(&mut dom);
    let seen = settled(&mut dom, seen).await;

    let opened = click(&mut dom, seen.all("class", "person-name")[0]);
    let opened = settled(&mut dom, opened).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("person-card"), "no card: {page}");
    for words in [
        HEARD,
        copy::menus::NEW_MESSAGE,
        copy::menus::COPY_ADDRESS,
        copy::menus::MAIL_WITH,
        copy::menus::EDIT_CONTACT,
    ] {
        assert!(page.contains(words), "the card has no {words:?}: {page}");
    }
    let copied = pick_named(&mut dom, &opened, copy::menus::COPY_ADDRESS).await;
    settled(&mut dom, copied).await;
    assert!(
        recorder.asked().contains(&Ask::Copy(HEARD.to_owned())),
        "{:?}",
        recorder.asked()
    );
    assert!(
        !dioxus_ssr::render(&dom).contains("person-card"),
        "the card stayed open after a pick"
    );
}
