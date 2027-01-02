//! Settings › Contacts over the reference fixture: a card made from New Contact, edited from its
//! row and deleted after asking; a group made from New Group and given a member.

use crate::settings::contacts::page::key_of;
use crate::ui::fixtures::{Seen, Work, click, dispatching, rebuild_into, type_into, work};
use crate::ui::settings::settings_root;
use crate::ui::settings_tests::window::{opened_on, settled};
use dioxus::core::VirtualDom;
use mail_core::client::contacts::people::Details;
use mail_ui_kit::settings_at::{SettingsAsked, SettingsAt};
use mail_ui_kit::view::PageId;
use mail_ui_model::copy;

/// Render until `holds` of the store, which a page writes from a task: quiet frames can pass
/// before a save lands. Fails when it never does.
async fn until(dom: &mut VirtualDom, seen: &mut Seen, holds: impl AsyncFn() -> bool) {
    crate::ui::fixtures::settle_until_read(
        dom,
        seen,
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        async |_| holds().await,
    )
    .await;
}

/// Pick `what` from the menu of the button beside the search.
async fn made_new(dom: &mut VirtualDom, seen: Seen, what: &str) -> Seen {
    let opened = click(
        dom,
        seen.one("id", crate::settings::contacts::page::NEW_BUTTON),
    )
    .merge(settled(dom).await);
    let picked = crate::ui::fixtures::pick_named(dom, &opened, what).await;
    seen.merge(opened).merge(picked).merge(settled(dom).await)
}

#[tokio::test]
async fn a_contact_is_made_edited_and_deleted_from_its_page() {
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let (mut dom, seen) = opened_on(&built, PageId::CONTACTS).await;
    let seen = made_new(&mut dom, seen, copy::controls::NEW_CONTACT).await;
    let typed = type_into(&mut dom, seen.one("id", "contact-name"), "Grace Hopper");
    let seen = seen.merge(typed);
    let typed = type_into(
        &mut dom,
        seen.one("id", "contact-email-0"),
        "grace@example.test",
    );
    let seen = seen.merge(typed);
    assert_eq!(
        client.stored().card_of("grace@example.test").await.unwrap(),
        None,
        "kept before Add Contact"
    );
    let clicked = click(&mut dom, seen.one("id", "contact-save"));
    let mut seen = seen.merge(clicked);
    until(&mut dom, &mut seen, async || {
        let kept = client.stored().card_of("grace@example.test").await;
        kept.unwrap().is_some()
    })
    .await;
    let seen = seen.merge(settled(&mut dom).await);
    let card = client
        .stored()
        .card_of("grace@example.test")
        .await
        .unwrap()
        .expect("Add Contact kept the card");
    assert_eq!(card.name, "Grace Hopper");

    let row = format!("contacts-pane-card-{}", key_of(&card.id.0));
    let clicked = click(&mut dom, seen.one("id", &row));
    let seen = seen.merge(clicked).merge(settled(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("value=\"Grace Hopper\""), "its page: {page}");
    let phone = *seen
        .all("id", "contact-phone-0")
        .last()
        .expect("the phone field");
    let typed = type_into(&mut dom, phone, "+1 555 0100");
    let seen = seen.merge(typed);
    let save = *seen.all("id", "contact-save").last().expect("Save");
    let clicked = click(&mut dom, save);
    let mut seen = seen.merge(clicked);
    let details = async || {
        let kept = client.stored().card(&card.id).await.unwrap().unwrap();
        mail_core::client::testing::core::contacts::people::details(&kept)
    };
    until(&mut dom, &mut seen, async || {
        details().await.phones == ["+1 555 0100"]
    })
    .await;
    let seen = seen.merge(settled(&mut dom).await);
    let kept = details().await;
    assert_eq!(
        kept.emails,
        ["grace@example.test"],
        "what was not touched stays"
    );

    let delete = seen.one("aria-label", &copy::confirm::delete_contact("Grace Hopper"));
    let seen = click(&mut dom, delete).merge(settled(&mut dom).await);
    assert!(
        client.stored().card(&card.id).await.unwrap().is_some(),
        "deleted before asking"
    );
    let confirm = *seen
        .all("data-role", "destructive")
        .last()
        .expect("the alert's Delete");
    let mut seen = click(&mut dom, confirm);
    until(&mut dom, &mut seen, async || {
        client.stored().card(&card.id).await.unwrap().is_none()
    })
    .await;
}

#[tokio::test]
async fn a_group_is_made_and_given_members_from_its_page() {
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let (mut dom, seen) = opened_on(&built, PageId::CONTACTS).await;
    let before = mail_ui_kit::book::every_group(&client).await.len();
    let listed = format!("aria-label=\"{}\"", copy::headers::GROUPS);
    assert_eq!(
        dioxus_ssr::render(&dom).contains(&listed),
        before > 0,
        "the groups are listed only when there are any"
    );
    let mut seen = made_new(&mut dom, seen, copy::controls::NEW_GROUP).await;
    until(&mut dom, &mut seen, async || {
        mail_ui_kit::book::every_group(&client).await.len() == before + 1
    })
    .await;
    let seen = seen.merge(settled(&mut dom).await);
    let groups = mail_ui_kit::book::every_group(&client).await;
    let made = groups
        .iter()
        .find(|group| group.members.is_empty())
        .expect("the new group")
        .clone();
    let seen = type_into(&mut dom, seen.one("id", "group-name"), "Team").onto(seen);
    let seen = type_into(
        &mut dom,
        seen.one("id", "group-add"),
        "ada@example.test, bob@example.test",
    )
    .onto(seen);
    let mut seen = click(&mut dom, seen.one("id", "group-add-button")).onto(seen);
    until(&mut dom, &mut seen, async || {
        let group = client.stored().group(&made.id).await.unwrap().unwrap();
        group.members == ["mailto:ada@example.test", "mailto:bob@example.test"]
    })
    .await;
    let back = click(&mut dom, seen.one("id", "contacts-pane-back-detail"));
    let mut seen = seen.merge(back);
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut seen,
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        |dom| dioxus_ssr::render(dom).contains(&listed),
    )
    .await;
    assert!(
        dioxus_ssr::render(&dom).contains(&listed),
        "the group made is not listed"
    );
}

/// A card called `name` at `email`, made before the window opens.
async fn card_named(built: &crate::ui::fixtures::Work, name: &str, email: &str) {
    let details = mail_core::client::contacts::people::Details {
        name: name.to_owned(),
        emails: vec![email.to_owned()],
        ..Default::default()
    };
    mail_ui_kit::book::keep_card(&crate::ui::fixtures::client(&built.store), None, &details)
        .await
        .unwrap_or_else(|why| panic!("a card: {why}"));
}

/// The search field filters once the box is still, not on each key of a burst; Escape empties
/// it at once and lists everyone again.
#[tokio::test]
async fn the_contacts_search_waits_for_a_pause_and_escape_empties_it() {
    use crate::ui::fixtures::{chord, settle_until};
    use dioxus::html::input_data::keyboard_types::Modifiers;
    use std::time::Duration;

    let built = work().await;
    card_named(&built, "Grace Hopper", "grace@example.test").await;
    card_named(&built, "Alan Turing", "alan@example.test").await;
    let (mut dom, mut seen) = opened_on(&built, PageId::CONTACTS).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("Grace Hopper") && page.contains("Alan Turing"),
        "{page}"
    );

    let field = seen.one("id", "contacts-pane-find");
    for typed in ["a", "al", "ala"] {
        type_into(&mut dom, field, typed);
    }
    let burst = dioxus_ssr::render(&dom);
    assert!(
        burst.contains("value=\"ala\"") && burst.contains("Grace Hopper"),
        "the list was filtered before the box was still:\n{burst}"
    );

    settle_until(
        &mut dom,
        &mut seen,
        Duration::from_millis(80),
        Duration::from_secs(10),
        |dom| !dioxus_ssr::render(dom).contains("Grace Hopper"),
    )
    .await;
    assert!(dioxus_ssr::render(&dom).contains("Alan Turing"));

    chord(&mut dom, "Escape", Modifiers::empty(), field);
    settled(&mut dom).await;
    let cleared = dioxus_ssr::render(&dom);
    assert!(
        !cleared.contains("value=\"ala\"")
            && cleared.contains("Grace Hopper")
            && cleared.contains("Alan Turing"),
        "Escape left the filter:\n{cleared}"
    );
}

#[tokio::test]
async fn contact_sync_is_turned_on_from_its_switch() {
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let vault = mail_core::client::Vault::in_memory();
    let address = "sync@gmail.com";
    let (account, clients) = mail_core::client::testing::google_signed_in(
        &built.store,
        &vault,
        address,
        &[
            "https://mail.google.com/",
            "https://www.googleapis.com/auth/carddav",
        ],
    )
    .await;
    let runtime = tokio::runtime::Handle::current();
    client.reach(mail_core::client::Reach::new(move |store| {
        mail_core::client::testing::core::mail::Mail::new(store, runtime.clone())
            .with_vault(vault.clone())
            .with_clients(clients.clone())
    }));
    let (mut dom, seen) = opened_on(&built, PageId::ACCOUNT).await;
    let tile = seen.one("aria-label", address);
    let mut seen = seen.merge(click(&mut dom, tile));
    let switch = crate::settings::contacts::sync::switch_id(&account);
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut seen,
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        |dom| dioxus_ssr::render(dom).contains(&switch),
    )
    .await;
    let switch = seen.one("id", &switch);
    let clicked = click(&mut dom, switch);
    let mut seen = seen.merge(clicked);
    until(&mut dom, &mut seen, async || {
        let state = client.contact_sync().state().await.unwrap();
        state.accounts.iter().any(|one| one.id == account && one.on)
    })
    .await;
}

#[tokio::test]
async fn add_address_book_says_which_field_is_empty() {
    let built = work().await;
    let (mut dom, seen) = opened_on(&built, PageId::CONTACTS).await;
    let row = seen.one("id", crate::settings::contacts::page::BOOKS_ROW);
    let seen = click(&mut dom, row).merge(settled(&mut dom).await);
    let address = type_into(
        &mut dom,
        seen.one("id", "contacts-sync-address"),
        "https://dav.example.test",
    );
    let seen = seen.merge(address);
    click(&mut dom, seen.one("id", "contacts-sync-add"));
    settled(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(copy::errors::TYPE_A_USER_NAME), "{page}");
    assert!(page.contains(copy::errors::TYPE_A_PASSWORD), "{page}");
    assert!(
        !page.contains(copy::errors::TYPE_A_BOOK_ADDRESS),
        "a filled field was called empty: {page}"
    );
}

/// The Settings window asked onto a new card's page for `name` at `address`, as Edit Contact…
/// asks, with all it has drawn.
async fn asked_for_new(
    built: &Work,
    name: &str,
    address: &str,
) -> (VirtualDom, Seen, SettingsAsked) {
    dispatching();
    let asked = SettingsAsked::default();
    asked.ask(SettingsAt::NewCard(Details::of(name, address)));
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(asked.clone());
    let mut seen = rebuild_into(&mut dom);
    let filled = format!("value=\"{name}\"");
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut seen,
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        |dom| dioxus_ssr::render(dom).contains(&filled),
    )
    .await;
    let seen = seen.merge(settled(&mut dom).await);
    (dom, seen, asked)
}

#[tokio::test]
async fn a_new_card_filled_in_for_a_sender_is_made_only_when_saved() {
    let (name, address) = ("Nadia Farouk", "nadia@example.test");
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);

    // Left as it opened: no question, and nothing kept.
    let (mut dom, seen, _) = asked_for_new(&built, name, address).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(&format!("value=\"{address}\"")), "{page}");
    // The window opened on the page, which is then in the stack's first slot.
    let back = click(&mut dom, seen.one("id", "contacts-pane-back-root"));
    let mut seen = seen.merge(back);
    // The list is drawn only once the page is left, which a question would have held up.
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut seen,
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        |dom| dioxus_ssr::render(dom).contains("id=\"contacts-pane-new\""),
    )
    .await;
    assert_eq!(client.stored().card_of(address).await.unwrap(), None);
    assert_eq!(client.stored().contact(address).await.unwrap(), None);

    // Saved: the card has the name and the address.
    let (mut dom, seen, asked) = asked_for_new(&built, name, address).await;
    assert_eq!(client.stored().card_of(address).await.unwrap(), None);
    let mut seen = click(&mut dom, seen.one("id", "contact-save")).onto(seen);
    until(&mut dom, &mut seen, async || {
        client.stored().card_of(address).await.unwrap().is_some()
    })
    .await;
    let card = client
        .stored()
        .card_of(address)
        .await
        .unwrap()
        .expect("Add Contact kept the card");
    assert_eq!(card.name, name);
    assert_eq!(card.addresses, [address]);
    // Settings opened again is on the card, not on a page that would make it a second time.
    let _ = settled(&mut dom).await;
    assert_eq!(asked.at(), SettingsAt::Card(card.id));
}
