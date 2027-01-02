//! The address book beyond what the window asks of the store with [`mail_store::contact::suggest`]:
//! importing and exporting `.vcf` files, and keeping it in step with the servers that have
//! contacts ([`sources`]), which a person turns on for an account ([`consent`]).

use mail_logic::contacts::Imported;
use mail_logic::contacts::spreadsheet::{self, SheetError};

use crate::error::CoreError;
use crate::runtime::books;
use mail_domain::pim::vcard::{self, Details, Email};
use mail_store::contact;
use mail_store::{Reads, StoreError, Write};
use people::PersonError;
use std::collections::BTreeSet;

pub mod consent;
pub mod groups;
pub mod merge;
pub mod people;
pub mod sources;

pub use mail_backends::How;
/// The address book's own types, which a front end names to read and edit it.
pub use mail_store::contact::{
    AddressBook, Card, CardId, Contact, Edit, Failure, Group, GroupId, Home, Kind, Origin, Source,
    SourceKind,
};
pub use sources::{BookSync, Synced};

/// The contacts that best match what was typed, best first, or the top of the book.
pub async fn find(
    reads: &mut impl Reads,
    typed: &str,
    limit: usize,
) -> Result<Vec<Contact>, CoreError> {
    Ok(contact::suggest(reads, typed, limit).await?)
}

/// The card that lists `address`, if one does.
pub async fn card_of(reads: &mut impl Reads, address: &str) -> Result<Option<Card>, CoreError> {
    Ok(contact::card_of(reads, address).await?)
}

/// Add a contact by hand, or give an address already in the book this name: the entry
/// autocomplete offers and, with a name, the card of the person on the Contacts page, which is
/// made when no card lists the address ([`people::create`]). A card of a book only read keeps
/// its name. An address with no name has nothing for a card to say, and gets none.
pub async fn add(
    write: &mut Write,
    address: &str,
    name: Option<&str>,
) -> Result<Contact, CoreError> {
    let entry = contact::put(write, address, name, &Origin::Manual).await?;
    contact::restore(write, &entry.address).await?;
    let done = match (contact::card_of(write, &entry.address).await?, name) {
        (None, Some(name)) => people::create(write, &Details::of(name, &entry.address))
            .await
            .map(drop),
        (Some(held), Some(name)) => {
            let mut details = people::details(&held);
            details.name = name.to_owned();
            people::save(write, &held.id, &details).await.map(drop)
        }
        (_, None) => Ok(()),
    };
    match done {
        Ok(()) => {}
        Err(PersonError::Core(error)) => return Err(error),
        // The entry has the name; the card is its address book's, which is only read.
        Err(PersonError::ReadOnly { .. }) => {}
        // Not of an address just taken by the book, under a card just read.
        Err(
            PersonError::Empty
            | PersonError::BadAddress(_)
            | PersonError::Gone
            | PersonError::InBook { .. },
        ) => return Err(CoreError::from(ContactError::NoContact(entry.address))),
    }
    Ok(entry)
}

/// Stop suggesting `address`, until it is written to again. Its entry and any card listing it
/// stay.
pub async fn dismiss(write: &mut Write, address: &str) -> Result<(), CoreError> {
    if contact::dismiss(write, address, jiff::Timestamp::now()).await? {
        Ok(())
    } else {
        Err(CoreError::from(ContactError::NoContact(address.to_owned())))
    }
}

/// Suggest `address` again: Undo of [`dismiss`].
pub async fn restore(write: &mut Write, address: &str) -> Result<(), CoreError> {
    if contact::restore(write, address).await? {
        Ok(())
    } else {
        Err(CoreError::from(ContactError::NoContact(address.to_owned())))
    }
}

/// Every contact in `bytes`, a vCard file or the CSV another address book exports
/// ([`spreadsheet`]): every address on every card, added by hand under the card's name, every
/// `KIND:group` card as a group of this book ([`import_group`]), and every other card kept whole
/// as a person's card of this book ([`people::import_card`]). What is imported stays on this
/// computer.
pub async fn import(write: &mut Write, bytes: &[u8]) -> Result<Imported, CoreError> {
    let (cards, unread) = match spreadsheet::read(bytes).map_err(ContactError::from)? {
        Some(sheet) => (sheet.cards, sheet.skipped),
        None => (vcard::parse_bytes(bytes), 0),
    };
    let mut done = Imported {
        cards: cards.len(),
        skipped: unread,
        ..Imported::default()
    };
    for card in &cards {
        if card.is_group() {
            import_group(write, card, &cards).await?;
            done.groups += 1;
        } else {
            match people::import_card(write, card).await? {
                people::Kept::Added => done.added += 1,
                people::Kept::Updated => done.updated += 1,
                people::Kept::Held => done.skipped += 1,
                people::Kept::Nothing => {
                    done.skipped += 1;
                    done.empty += 1;
                    continue;
                }
            }
            done.people += 1;
        }
        let addresses = card.addresses_by_preference();
        if card.is_group() && addresses.is_empty() {
            continue;
        }
        if addresses.is_empty() {
            done.empty += 1;
        }
        let name = card.display_name();
        for address in addresses {
            // One malformed address on a card does not stop the rest of the file. A store that
            // will not write does: counting it as a bad address would report an import that
            // saved nothing as one that worked.
            match contact::put(write, address, name.as_deref(), &Origin::Manual).await {
                Ok(entry) => {
                    contact::restore(write, &entry.address).await?;
                    done.addresses += 1;
                }
                Err(StoreError::Conflict { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(done)
}

/// `card`, a `KIND:group`, as a group made here, replacing one imported before with its `UID`.
///
/// Every member is kept as written, with one change: a `urn:uuid:` naming another card of the
/// same file becomes that card's `mailto:`. Its addresses are imported by hand, and a hand-added
/// contact has no `UID` for the member to find it by afterwards. A member naming nothing in the
/// file stays as it was, to be found in a synced book or kept unresolved.
async fn import_group(
    write: &mut Write,
    card: &vcard::Card,
    file: &[vcard::Card],
) -> Result<(), StoreError> {
    let uid = card
        .uid
        .clone()
        .unwrap_or_else(|| people::uid_of(&vcard::write(card)));
    let members = card
        .members
        .iter()
        .map(|uri| match vcard::Member::of(uri) {
            vcard::Member::Card(key) => file
                .iter()
                .filter(|other| !other.is_group())
                .find(|other| other.uid.as_deref().map(vcard::uid_key) == Some(key.clone()))
                .and_then(|other| other.addresses_by_preference().first().copied())
                .map(|address| format!("mailto:{address}"))
                .unwrap_or_else(|| uri.clone()),
            vcard::Member::Mailto(_) => uri.clone(),
        })
        .collect();
    let group = Group {
        id: GroupId::local(&uid),
        uid: Some(uid),
        // a card with no display name makes a group with an empty name
        name: card.display_name().unwrap_or_default(),
        members,
        vcard: String::new(),
        etag: None,
        home: Home::Local,
    };
    let vcard = books::group_card(&group);
    contact::put_group(write, &Group { vcard, ..group }).await
}

/// The book as vCard 4.0: every synced person's card as the address book holds it, every group
/// as a `KIND:group` card, every person's card made here, then one card per address the user
/// added or has written to that no card covers. Addresses only ever heard from are not the user's
/// contacts and are left out, as are the user's own and any taken out of the suggestions.
pub async fn export(reads: &mut impl Reads) -> Result<String, CoreError> {
    let groups = contact::groups(reads).await?;
    let people = contact::cards(reads).await?;
    let covered: BTreeSet<&String> = people.iter().flat_map(|p| &p.addresses).collect();
    let held = people
        .iter()
        .filter(|p| p.home.book().is_some())
        .map(|p| p.vcard.clone())
        .chain(groups.iter().map(books::group_card))
        .chain(
            people
                .iter()
                .filter(|p| p.home == Home::Local)
                .map(|p| p.vcard.clone()),
        );
    let dismissed: BTreeSet<String> = contact::dismissed(reads).await?.into_iter().collect();
    let mut cards: Vec<vcard::Card> = held
        .flat_map(|text| vcard::parse(&text).into_iter().take(1))
        .collect();
    cards.extend(
        contact::list(reads)
            .await?
            .into_iter()
            .filter(|contact| {
                let theirs = contact.origin != Origin::History || contact.written.count > 0;
                theirs
                    && contact.kind != Kind::Own
                    && !covered.contains(&contact.address)
                    && !dismissed.contains(&contact.address)
            })
            .map(|contact| vcard::Card {
                formatted_name: contact.name.clone(),
                emails: vec![Email {
                    address: contact.address.clone(),
                    kinds: Vec::new(),
                    pref: None,
                }],
                ..vcard::Card::new()
            }),
    );
    Ok(vcard::write_all(&cards))
}

/// Whether what lives at `home` belongs to an address book nothing here may change.
async fn read_only(reads: &mut impl Reads, home: &Home) -> Result<bool, StoreError> {
    let Some(url) = home.book() else {
        return Ok(false);
    };
    Ok(contact::book(reads, url)
        .await?
        .is_some_and(|book| book.read_only))
}

/// The URL `text` names, taken as `https` when it says no scheme.
fn parse_url(text: &str) -> Result<url::Url, CoreError> {
    let with_scheme = if text.contains("://") {
        text.to_owned()
    } else {
        format!("https://{text}")
    };
    url::Url::parse(&with_scheme).map_err(|source| {
        CoreError::from(ContactError::NotAUrl {
            text: text.to_owned(),
            source,
        })
    })
}

/// Why an address book or a contact could not be used as asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ContactError {
    #[error("no contact {0:?}")]
    NoContact(String),
    #[error(transparent)]
    Unreadable(#[from] SheetError),
    #[error("those addresses are all on one card")]
    OneCard,
    #[error("{0:?} is in an address book that is only read")]
    ReadOnlyCard(String),
    #[error("no address book was found there")]
    NoBook,
    #[error("that address book is being synced already")]
    Busy,
    #[error("that address book is not kept any more")]
    NoSource,
    /// The sign-in does not allow contacts to be read: turning contact sync on asks for it.
    #[error("this sign-in does not allow contacts to be read")]
    NotPermitted,
    #[error("this account's provider offers no contacts to sync")]
    NotOffered,
    #[error("{text:?} is not a URL: {source}")]
    NotAUrl {
        text: String,
        #[source]
        source: url::ParseError,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_host_is_taken_as_https() {
        assert_eq!(
            parse_url("dav.example.test/book").unwrap().as_str(),
            "https://dav.example.test/book"
        );
    }

    /// A store that will not write is not a malformed address: the import fails, rather than
    /// report success with nothing saved.
    #[tokio::test]
    async fn an_import_the_store_refuses_fails_and_a_malformed_address_does_not() {
        let card =
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ren\r\nEMAIL:ren@example.test\r\nEND:VCARD\r\n";
        let (_dir, refusing) = mail_store::testing::open().await;
        mail_store::testing::refuse_contact_writes(&refusing).await;
        let mut write = refusing.write().await.unwrap();
        let failed = import(&mut write, card.as_bytes()).await;
        assert!(matches!(failed, Err(CoreError::Store(_))), "{failed:?}");

        let malformed =
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Nobody\r\nEMAIL:not an address\r\nEND:VCARD\r\n";
        let (_dir, store) = mail_store::testing::open().await;
        let mut write = store.write().await.unwrap();
        let imported = import(&mut write, malformed.as_bytes()).await.unwrap();
        assert_eq!(imported.addresses, 0);
        assert_eq!(imported.cards, 1);
    }

    #[tokio::test]
    async fn an_imported_file_is_offered_and_exported_back_as_4_0() {
        let (_dir, store) = mail_store::testing::open().await;
        let mut write = store.write().await.unwrap();
        let file = "BEGIN:VCARD\r\nVERSION:2.1\r\nFN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:Ren=C3=A9e\r\n\
                    EMAIL;INTERNET:Renee@example.test\r\nEND:VCARD\r\n\
                    BEGIN:VCARD\r\nVERSION:3.0\r\nFN:No Mail\r\nTEL:1\r\nEND:VCARD\r\n";
        let imported = import(&mut write, file.as_bytes()).await.unwrap();
        assert_eq!(
            imported,
            Imported {
                cards: 2,
                addresses: 1,
                groups: 0,
                people: 2,
                empty: 1,
                added: 2,
                updated: 0,
                skipped: 0,
            }
        );
        let found = find(&mut write, "ren", 5).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name.as_deref(), Some("Renée"));
        assert_eq!(found[0].address, "renee@example.test");
        let exported = export(&mut write).await.unwrap();
        let back = vcard::parse(&exported);
        assert_eq!(
            back.len(),
            2,
            "a card with no address is still a person's card"
        );
        assert_eq!(back[0].formatted_name.as_deref(), Some("No Mail"));
        assert_eq!(back[0].phones[0].number, "1");
        assert_eq!(back[1].formatted_name.as_deref(), Some("Renée"));
        assert_eq!(
            back[1].emails[0].address, "Renee@example.test",
            "as the card wrote it"
        );
        assert!(exported.contains("VERSION:4.0"));
        assert!(find(&mut write, "zzz", 5).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_group_in_a_file_is_imported_as_a_group_and_exported_as_one() {
        let file = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:urn:uuid:4fbe8971-0bc3-424c-9c26-36c3e1eff6b1\r\n\
                    FN:Grace\r\nEMAIL:grace@example.test\r\nEND:VCARD\r\n\
                    BEGIN:VCARD\r\nVERSION:4.0\r\nKIND:group\r\nUID:team-1\r\nFN:Team\r\n\
                    MEMBER:URN:UUID:4FBE8971-0BC3-424C-9C26-36C3E1EFF6B1\r\n\
                    MEMBER:mailto:ada@example.test\r\n\
                    MEMBER:urn:uuid:ffffffff-0000-4000-8000-000000000000\r\nEND:VCARD\r\n";
        let (_dir, store) = mail_store::testing::open().await;
        let mut write = store.write().await.unwrap();
        let before = contact::groups(&mut write).await.unwrap().len();
        let imported = import(&mut write, file.as_bytes()).await.unwrap();
        assert_eq!((imported.groups, imported.cards), (1, 2));
        let groups = contact::groups(&mut write).await.unwrap();
        assert_eq!(groups.len(), before + 1);
        assert_eq!(groups[0].id, GroupId::local("team-1"));
        assert_eq!(
            groups[0].members,
            [
                "mailto:grace@example.test",
                "mailto:ada@example.test",
                "urn:uuid:ffffffff-0000-4000-8000-000000000000",
            ],
            "a card of the same file becomes its address; a card of none is kept as written"
        );
        // Importing the same file again replaces the group rather than adding a second.
        import(&mut write, file.as_bytes()).await.unwrap();
        assert_eq!(contact::groups(&mut write).await.unwrap().len(), before + 1);

        let out = export(&mut write).await.unwrap();
        let team = vcard::parse(&out)
            .into_iter()
            .find(|card| card.is_group())
            .unwrap_or_else(|| panic!("no group exported:\n{out}"));
        assert_eq!(team.uid.as_deref(), Some("team-1"));
        assert_eq!(team.members, groups[0].members);
    }
}
