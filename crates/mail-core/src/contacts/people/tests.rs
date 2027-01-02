//! People's cards against a real store: made, edited onto what the card already says, forgotten,
//! added from mail, and the book autocomplete ranks kept in step.

use super::*;
use mail_domain::pim::vcard::Postal;
use mail_store::contact::AddressBook;
use mail_store::{Store, Write};

const BOOK: &str = "https://dav.example.test/book/";
const PHOTO: &str = "data:image/png;base64,iVBORw0KGgo=";

async fn open() -> (tempfile::TempDir, Store) {
    mail_store::testing::open().await
}

/// A synced card, as a sync keeps it, with a type on its address and a property nothing reads.
async fn synced(write: &mut Write) -> Card {
    let text = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:grace-1\r\nFN:Grace Hopper\r\n\
                N:Hopper;Grace;;;\r\nEMAIL;TYPE=work;PREF=1:grace@example.test\r\n\
                TEL;TYPE=cell:+1 555\r\nBDAY:19061209\r\nEND:VCARD\r\n";
    let card = vcard::parse(text).remove(0);
    let href = format!("{BOOK}grace.vcf");
    let person = person_card(
        &card,
        text.to_owned(),
        CardId(href.clone()),
        Home::Book {
            url: BOOK.to_owned(),
            href,
            edit: Edit::Synced,
        },
    );
    contact::put_book(
        write,
        &AddressBook {
            url: BOOK.to_owned(),
            ..AddressBook::default()
        },
    )
    .await
    .unwrap();
    contact::put_card(write, &person).await.unwrap();
    contact::put(
        write,
        "grace@example.test",
        Some("Grace Hopper"),
        &Origin::Book(format!("carddav:{BOOK}")),
    )
    .await
    .unwrap();
    person
}

async fn origin(write: &mut Write, address: &str) -> Option<(Option<String>, Origin)> {
    contact::get(write, address)
        .await
        .unwrap()
        .map(|contact| (contact.name, contact.origin))
}

#[tokio::test]
async fn a_new_card_is_listed_says_what_it_was_given_and_names_its_addresses() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let given = Details {
        name: "Ada Lovelace".to_owned(),
        emails: vec!["Ada@Example.test".to_owned(), " ".to_owned()],
        phones: vec!["+44 20 1".to_owned()],
        postal: vec![Postal {
            street: "12 St James's Square".to_owned(),
            locality: "London".to_owned(),
            ..Postal::default()
        }],
        org: "Analytical Engines".to_owned(),
        note: "Wrote the first program.".to_owned(),
        photo: Some(PHOTO.to_owned()),
    };
    let made = create(&mut write, &given).await.unwrap();
    assert_eq!(made.home, Home::Local);
    assert_eq!(made.addresses, ["ada@example.test"]);
    assert_eq!(
        listed(&mut write, "lov").await.unwrap(),
        std::slice::from_ref(&made)
    );
    assert_eq!(
        listed(&mut write, "example").await.unwrap(),
        std::slice::from_ref(&made)
    );
    assert!(listed(&mut write, "grace").await.unwrap().is_empty());
    let back = details(&made);
    assert_eq!(
        back,
        Details {
            emails: vec!["Ada@Example.test".to_owned()],
            ..given
        },
        "the blank address is left out"
    );
    assert_eq!(
        origin(&mut write, "ada@example.test").await,
        Some((Some("Ada Lovelace".to_owned()), Origin::Manual))
    );
    assert_eq!(
        photo_of(&mut write, "ADA@example.test").await.as_deref(),
        Some(PHOTO)
    );
}

#[tokio::test]
async fn an_edit_is_made_onto_the_card_and_a_synced_one_is_marked_for_writing_back() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let held = synced(&mut write).await;
    let mut edit = details(&held);
    edit.emails.push("amazing.grace@example.test".to_owned());
    edit.note = "Rear admiral.".to_owned();
    let saved = save(&mut write, &held.id, &edit).await.unwrap();
    assert!(matches!(
        saved.home,
        Home::Book {
            edit: Edit::Edited,
            ..
        }
    ));
    let card = vcard::parse(&saved.vcard).remove(0);
    assert_eq!(
        card.emails[0].kinds,
        ["work"],
        "a kept address keeps its type"
    );
    assert_eq!(card.emails[0].pref, Some(1));
    assert_eq!(card.phones[0].kinds, ["cell"]);
    assert!(card.name.is_some(), "the name did not change, so N stays");
    assert!(
        card.other.iter().any(|line| line.name == "BDAY"),
        "what the editor does not show rides along"
    );
    assert_eq!(card.note.as_deref(), Some("Rear admiral."));
    assert_eq!(
        origin(&mut write, "amazing.grace@example.test").await,
        Some((
            Some("Grace Hopper".to_owned()),
            Origin::Book(format!("carddav:{BOOK}"))
        )),
        "a synced card's new address is its book's"
    );

    edit.name = "Admiral Hopper".to_owned();
    edit.emails = vec!["amazing.grace@example.test".to_owned()];
    let saved = save(&mut write, &held.id, &edit).await.unwrap();
    let card = vcard::parse(&saved.vcard).remove(0);
    assert_eq!(card.name, None, "N no longer says the name");
    assert_eq!(saved.name, "Admiral Hopper");
    assert_eq!(
        origin(&mut write, "grace@example.test").await,
        None,
        "an address taken off, that no mail knew, goes"
    );
    // A card of a book only read is that book's to delete.
    contact::put_book(
        &mut write,
        &AddressBook {
            url: BOOK.to_owned(),
            read_only: true,
            ..AddressBook::default()
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        forget(&mut write, &held.id).await,
        Err(PersonError::InBook { name }) if name == "Admiral Hopper"
    ));
}

#[tokio::test]
async fn a_synced_card_deleted_here_is_owed_to_its_server() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let held = synced(&mut write).await;
    forget(&mut write, &held.id).await.unwrap();
    assert_eq!(contact::card(&mut write, &held.id).await.unwrap(), None);
    let owed = contact::gone(&mut write, BOOK).await.unwrap();
    assert_eq!(owed.len(), 1);
    assert_eq!(owed[0].href, held.id.0);
}

#[tokio::test]
async fn edits_that_cannot_be_made_say_why() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let cases: Vec<(&str, Details, &str)> = vec![
        ("nothing to call it", Details::default(), "empty"),
        (
            "an address that is not one",
            Details {
                name: "Ada".to_owned(),
                emails: vec!["not an address".to_owned()],
                ..Details::default()
            },
            "bad",
        ),
    ];
    for (name, given, want) in cases {
        let got = match create(&mut write, &given).await {
            Err(PersonError::Empty) => "empty",
            Err(PersonError::BadAddress(_)) => "bad",
            other => panic!("{name}: {other:?}"),
        };
        assert_eq!(got, want, "{name}");
    }
    assert!(matches!(
        save(
            &mut write,
            &CardId::local("nobody"),
            &Details::of("A", "a@example.test")
        )
        .await,
        Err(PersonError::Gone)
    ));
    assert!(
        contact::cards(&mut write).await.unwrap().is_empty(),
        "nothing was kept"
    );
}

#[tokio::test]
async fn a_card_forgotten_hands_its_addresses_back_to_the_mail_that_knew_them() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let made = create(&mut write, &Details::of("Bob", "bob@example.test"))
        .await
        .unwrap();
    contact::put(&mut write, "bob@example.test", None, &Origin::Manual)
        .await
        .unwrap();
    forget(&mut write, &made.id).await.unwrap();
    assert_eq!(contact::card(&mut write, &made.id).await.unwrap(), None);
    assert_eq!(origin(&mut write, "bob@example.test").await, None);
    assert!(matches!(
        forget(&mut write, &made.id).await,
        Err(PersonError::Gone)
    ));
}

#[tokio::test]
async fn a_sender_is_added_once_named_as_the_book_names_them() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    contact::put(
        &mut write,
        "cy@example.test",
        Some("Cy Twombly"),
        &Origin::History,
    )
    .await
    .unwrap();
    let Added::New(made) = add_sender(&mut write, "Cy@example.test", "cy")
        .await
        .unwrap()
    else {
        panic!("a new card");
    };
    assert_eq!(made.name, "Cy Twombly");
    assert!(matches!(
        add_sender(&mut write, "cy@example.test", "Someone")
            .await
            .unwrap(),
        Added::Already(held) if held.id == made.id
    ));
    assert_eq!(contact::cards(&mut write).await.unwrap().len(), 1);
}

#[tokio::test]
async fn only_a_photo_written_into_the_card_is_shown() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let cases = [
        (Some(PHOTO), Some(PHOTO)),
        (Some("https://tracker.example/p.png"), None),
        (None, None),
    ];
    for (n, (photo, want)) in cases.into_iter().enumerate() {
        let address = format!("p{n}@example.test");
        create(
            &mut write,
            &Details {
                photo: photo.map(str::to_owned),
                ..Details::of("P", &address)
            },
        )
        .await
        .unwrap();
        assert_eq!(
            photo_of(&mut write, &address).await.as_deref(),
            want,
            "{photo:?}"
        );
    }
    assert_eq!(photo_of(&mut write, "nobody@example.test").await, None);
}

/// A card with no `UID` imported a second time is the one already here.
#[tokio::test]
async fn a_card_without_a_uid_imported_twice_is_one_person() {
    let (_dir, store) = open().await;
    let card = b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Grace Hopper\r\n\
                 EMAIL:grace@example.test\r\nEND:VCARD\r\n";
    let mut write = store.write().await.unwrap();
    for _ in 0..2 {
        crate::contacts::import(&mut write, card).await.unwrap();
    }
    assert_eq!(contact::cards(&mut write).await.unwrap().len(), 1);
}

/// Merged cards say all that each said, and Undo makes them the cards they were.
#[tokio::test]
async fn a_merge_loses_nothing_and_is_undone() {
    use crate::contacts::merge::{merge, unmerge};
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let first = create(
        &mut write,
        &Details {
            phones: vec!["1".to_owned()],
            note: "First.".to_owned(),
            ..Details::of("Ada", "ada@example.test")
        },
    )
    .await
    .unwrap();
    let second = create(
        &mut write,
        &Details {
            emails: vec![
                "ada@example.test".to_owned(),
                "a@home.example.test".to_owned(),
            ],
            phones: vec!["2".to_owned()],
            note: "Second.".to_owned(),
            ..Details::of("Ada King", "")
        },
    )
    .await
    .unwrap();

    let done = merge(&mut write, &[first.id.clone(), second.id.clone()])
        .await
        .unwrap();
    assert_eq!(contact::cards(&mut write).await.unwrap().len(), 1);
    let one = details(&done.card);
    assert_eq!(one.emails, ["ada@example.test", "a@home.example.test"]);
    assert_eq!(one.phones, ["1", "2"]);
    for said in ["First.", "Second.", "Ada King"] {
        assert!(one.note.contains(said), "{:?}", one.note);
    }

    unmerge(&mut write, &done).await.unwrap();
    let mut back = contact::cards(&mut write).await.unwrap();
    back.sort_by(|a, b| a.id.0.cmp(&b.id.0));
    let mut were = vec![first, second];
    were.sort_by(|a, b| a.id.0.cmp(&b.id.0));
    assert_eq!(back, were);
}
