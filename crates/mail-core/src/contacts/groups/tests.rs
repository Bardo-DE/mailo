//! Contact groups against a real store: who a group expands to, which groups To offers, and the
//! edits — a synced group's marked for writing back.

use super::*;
use mail_store::contact::{AddressBook, Card, CardId, Origin};
use mail_store::{Store, Write};

const BOOK: &str = "https://dav.example.test/book/";
const GRACE_UID: &str = "urn:uuid:4fbe8971-0bc3-424c-9c26-36c3e1eff6b1";
const NOBODY: &str = "urn:uuid:ffffffff-0000-4000-8000-000000000000";
/// Added by hand and never written to.
const ADDED: &str = "dara.quinn@example.test";
const WRITTEN: &str = "daniel@example.test";

/// A store whose book holds two people by hand.
async fn the_book() -> (tempfile::TempDir, Store) {
    let (dir, store) = mail_store::testing::open().await;
    let mut write = store.write().await.unwrap();
    contact::put(&mut write, ADDED, Some("Dara Quinn"), &Origin::Manual)
        .await
        .unwrap();
    contact::put(&mut write, WRITTEN, Some("Daniel Brook"), &Origin::Manual)
        .await
        .unwrap();
    write.commit().await.unwrap();
    (dir, store)
}

/// A synced book holding Grace's card, whose `UID` a member names. The card is stored without
/// its `UID` as a column, so only the card's text says it.
async fn with_grace(write: &mut Write) {
    let vcard = format!(
        "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:{}\r\nFN:Grace Hopper\r\n\
         EMAIL:grace@example.test\r\nEND:VCARD\r\n",
        GRACE_UID.to_uppercase().replace("URN:UUID:", "")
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
    let href = format!("{BOOK}grace.vcf");
    contact::put_card(
        write,
        &Card {
            id: CardId(href.clone()),
            name: "Grace Hopper".to_owned(),
            addresses: vec!["grace@example.test".to_owned()],
            vcard,
            uid: None,
            etag: Some("\"1\"".to_owned()),
            home: Home::Book {
                url: BOOK.to_owned(),
                href,
                edit: Edit::Synced,
            },
        },
    )
    .await
    .unwrap();
    contact::put(
        write,
        "grace@example.test",
        Some("Grace Hopper"),
        &Origin::Book(format!("carddav:{BOOK}")),
    )
    .await
    .unwrap();
}

fn group(uid: &str, name: &str, members: &[&str], home: Home) -> Group {
    Group {
        id: match &home {
            Home::Local => GroupId::local(uid),
            Home::Book { href, .. } => GroupId(href.clone()),
        },
        uid: Some(uid.to_owned()),
        name: name.to_owned(),
        members: members.iter().map(|m| (*m).to_owned()).collect(),
        vcard: String::new(),
        etag: None,
        home,
    }
}

fn addresses(people: &[Person]) -> Vec<&str> {
    people.iter().map(|p| p.address.as_str()).collect()
}

#[tokio::test]
async fn a_group_expands_by_address_by_card_and_by_nested_group_and_keeps_what_it_cannot_find() {
    let (_dir, store) = the_book().await;
    let mut write = store.write().await.unwrap();
    with_grace(&mut write).await;
    let inner = group(
        "inner-1",
        "Inner",
        &[&format!("mailto:{WRITTEN}"), "mailto:Grace@Example.test"],
        Home::Local,
    );
    let outer = group(
        "outer-1",
        "Outer",
        &[
            &format!("mailto:{ADDED}"),
            GRACE_UID,
            "urn:uuid:inner-1",
            NOBODY,
            "mailto:",
            // Names itself: nothing more to add, and no endless walk.
            "outer-1",
        ],
        Home::Local,
    );
    contact::put_group(&mut write, &inner).await.unwrap();
    contact::put_group(&mut write, &outer).await.unwrap();

    let expanded = expand(&mut write, &outer).await;
    assert_eq!(
        addresses(&expanded.people),
        [ADDED, "grace@example.test", WRITTEN],
        "each address once, in the group's order"
    );
    assert_eq!(expanded.people[1].name, "Grace Hopper");
    assert_eq!(expanded.unresolved, [NOBODY, "mailto:"]);
    // Expanding changes nothing stored: the unresolved member is still a member.
    assert_eq!(
        contact::group(&mut write, &outer.id).await.unwrap(),
        Some(outer)
    );
}

#[tokio::test]
async fn to_offers_a_group_by_a_word_of_its_name_and_not_one_of_nobody() {
    let (_dir, store) = the_book().await;
    let mut write = store.write().await.unwrap();
    let before = offers(&mut write, "fam").await;
    let family = group(
        "fam-1",
        "The Family",
        &[&format!("mailto:{WRITTEN}"), &format!("mailto:{ADDED}")],
        Home::Local,
    );
    contact::put_group(&mut write, &family).await.unwrap();
    contact::put_group(
        &mut write,
        &group("fam-2", "Family nobody", &[], Home::Local),
    )
    .await
    .unwrap();
    contact::put_group(
        &mut write,
        &group("fam-3", "Family unknown", &[NOBODY], Home::Local),
    )
    .await
    .unwrap();
    let after = offers(&mut write, "fam").await;
    assert!(before.is_empty());
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(after[0].id, family.id);
    assert_eq!(addresses(&after[0].expanded.people), [WRITTEN, ADDED]);
    assert!(
        offers(&mut write, "amily").await.is_empty(),
        "a word's start, not its middle"
    );
    assert_eq!(offers(&mut write, "the fam").await.len(), 1);
    assert_eq!(
        listed(&mut write, "fam").await.unwrap().len(),
        3,
        "the listing has them all"
    );
}

#[tokio::test]
async fn an_edit_to_a_synced_group_is_marked_for_the_next_sync_and_a_local_one_is_just_kept() {
    let (_dir, store) = the_book().await;
    let mut write = store.write().await.unwrap();
    contact::put_book(
        &mut write,
        &AddressBook {
            url: BOOK.to_owned(),
            ..AddressBook::default()
        },
    )
    .await
    .unwrap();
    let href = format!("{BOOK}team.vcf");
    let synced = group(
        "team-1",
        "Team",
        &[NOBODY],
        Home::Book {
            url: BOOK.to_owned(),
            href: href.clone(),
            edit: Edit::Synced,
        },
    );
    contact::put_group(&mut write, &synced).await.unwrap();
    let local = create(&mut write, "  Lunch  ").await.unwrap();
    assert_eq!(local.name, "Lunch");
    assert!(local.members.is_empty(), "a new group has nobody yet");
    assert!(matches!(
        create(&mut write, "  ").await,
        Err(GroupError::NoName)
    ));

    let added = add(
        &mut write,
        &synced.id,
        &format!("{ADDED}, Daniel <{WRITTEN}>"),
    )
    .await
    .unwrap();
    assert_eq!(
        added.members,
        [
            NOBODY.to_owned(),
            format!("mailto:{ADDED}"),
            format!("mailto:{WRITTEN}")
        ],
        "the unresolved member stays"
    );
    assert_eq!(
        added.home,
        Home::Book {
            url: BOOK.to_owned(),
            href,
            edit: Edit::Edited
        }
    );
    let twice = add(&mut write, &synced.id, ADDED).await.unwrap();
    assert_eq!(
        twice.members.len(),
        3,
        "an address already in it is not added again"
    );
    let removed = remove(&mut write, &synced.id, &format!("mailto:{ADDED}"))
        .await
        .unwrap();
    assert_eq!(removed.members.len(), 2);
    let renamed = rename(&mut write, &local.id, "Lunch club").await.unwrap();
    assert_eq!(renamed.home, Home::Local);
    assert!(matches!(
        rename(&mut write, &local.id, "  ").await,
        Err(GroupError::NoName)
    ));
    assert!(matches!(
        rename(&mut write, &GroupId::local("urn:uuid:none"), "Nobody").await,
        Err(GroupError::Gone)
    ));

    assert!(
        matches!(forget(&mut write, &synced.id).await, Err(GroupError::InBook { name }) if name == "Team"),
        "a synced group is its book's to delete"
    );
    let before = contact::groups(&mut write).await.unwrap().len();
    forget(&mut write, &local.id).await.unwrap();
    assert_eq!(contact::groups(&mut write).await.unwrap().len(), before - 1);
}

#[tokio::test]
async fn a_member_is_labelled_by_whom_it_names() {
    let (_dir, store) = the_book().await;
    let mut write = store.write().await.unwrap();
    with_grace(&mut write).await;
    let g = group(
        "g",
        "G",
        &[GRACE_UID, NOBODY, &format!("mailto:{ADDED}")],
        Home::Local,
    );
    let labels: Vec<Labelled> = members(&mut write, &g)
        .await
        .into_iter()
        .map(|(_, label)| label)
        .collect();
    assert_eq!(
        labels[0],
        Labelled::Named(Person {
            name: "Grace Hopper".to_owned(),
            address: "grace@example.test".to_owned()
        })
    );
    assert_eq!(labels[1], Labelled::NotFound);
    assert!(
        matches!(&labels[2], Labelled::Named(person) if person.address == ADDED),
        "{labels:?}"
    );
}
