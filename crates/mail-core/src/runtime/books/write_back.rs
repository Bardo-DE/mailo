//! What was made, edited or deleted here, sent to the server that has the address book.

use super::group::group_card;
use super::make_local;
use super::person::merged;
use crate::runtime::RuntimeError;
use mail_backends::{Books, CardDelete, CardPut};
use mail_domain::pim::vcard::{self, Version};
use mail_store::contact::{self, AddressBook, Card, Edit, Gone, Group, Home};
use mail_store::{Reads, Store, StoreError, Write};

/// A group or a person's card edited here that one sync did not write back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unwritten {
    pub name: String,
    pub why: String,
}

/// A group or a person's card: one card on the server either way.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Group(Group),
    Person(Card),
}

impl Entry {
    fn home(&self) -> &Home {
        match self {
            Entry::Group(group) => &group.home,
            Entry::Person(card) => &card.home,
        }
    }

    fn name(&self) -> String {
        match self {
            Entry::Group(group) => group.name.clone(),
            Entry::Person(card) => card.name.clone(),
        }
    }

    /// The card to send: `server`'s, as it stands, with what is edited here put over it, so
    /// that what this side does not decide or show goes back as the server has it.
    fn over(&self, server: String) -> String {
        match self {
            Entry::Group(group) => group_card(&Group {
                vcard: server,
                ..group.clone()
            }),
            Entry::Person(card) => merged(&card.vcard, &server),
        }
    }

    /// This, as the server took it. With no etag back the server may have changed what it
    /// stored: an absent one differs from whatever the next listing says, so that sync fetches
    /// it again.
    fn stored(self, vcard: String, etag: Option<String>) -> Self {
        match self {
            Entry::Group(group) => Entry::Group(Group {
                vcard,
                etag,
                home: group.home.clone().marked(Edit::Synced),
                ..group
            }),
            Entry::Person(card) => Entry::Person(Card {
                vcard,
                etag,
                home: card.home.clone().marked(Edit::Synced),
                ..card
            }),
        }
    }

    /// This, with its edit marked as one the server does not take.
    fn refused(self) -> Self {
        match self {
            Entry::Group(group) => Entry::Group(Group {
                home: group.home.clone().marked(Edit::Refused),
                ..group
            }),
            Entry::Person(card) => Entry::Person(Card {
                home: card.home.clone().marked(Edit::Refused),
                ..card
            }),
        }
    }

    /// This, as the store has it now.
    async fn held(&self, reads: &mut impl Reads) -> Result<Option<Self>, StoreError> {
        Ok(match self {
            Entry::Group(group) => contact::group(reads, &group.id).await?.map(Entry::Group),
            Entry::Person(card) => contact::card(reads, &card.id).await?.map(Entry::Person),
        })
    }

    async fn put(&self, write: &mut Write) -> Result<(), StoreError> {
        match self {
            Entry::Group(group) => contact::put_group(write, group).await,
            Entry::Person(card) => contact::put_card(write, card).await,
        }
    }
}

/// Every group and person's card of the book `book` edited here.
async fn edited(reads: &mut impl Reads, book: &str) -> Result<Vec<Entry>, StoreError> {
    let groups = contact::groups(reads).await?.into_iter().map(Entry::Group);
    let people = contact::cards_in_book(reads, book).await?;
    Ok(groups
        .chain(people.into_iter().map(Entry::Person))
        .filter(|entry| entry.home().is_edited() && entry.home().book() == Some(book))
        .collect())
}

/// Keep `now` in place of `sent`, unless it was edited again, or went, while it was on its way:
/// that edit is still to be sent, and the next sync sends it.
///
/// A person's card kept as synced is one its server has with whatever was merged into it, so the
/// merged ones may be deleted there. One kept as refused never will be, so they come back; they
/// are returned, to be said.
async fn replace(store: &Store, sent: &Entry, now: Entry) -> Result<Vec<Unwritten>, RuntimeError> {
    let mut write = store.write().await?;
    let mut back = Vec::new();
    match sent.held(&mut write).await? {
        Some(held) if held == *sent => {
            now.put(&mut write).await?;
            if let Entry::Person(card) = &now {
                match &card.home {
                    Home::Book {
                        edit: Edit::Synced, ..
                    } => contact::settle_into(&mut write, &card.id).await?,
                    Home::Book {
                        edit: Edit::Refused,
                        ..
                    } => back = not_taken(contact::drop_into(&mut write, &card.id).await?),
                    Home::Book {
                        edit: Edit::Edited | Edit::New,
                        ..
                    }
                    | Home::Local => {}
                }
            }
        }
        Some(_) => {}
        None => owe_newer(&mut write, &now).await?,
    }
    write.commit().await?;
    Ok(back)
}

/// What is said of each of `back`, cards merged into one the server did not take.
fn not_taken(back: Vec<Gone>) -> Vec<Unwritten> {
    back.into_iter()
        .map(|gone| Unwritten {
            name: gone.name,
            why: "the server did not take the card it was merged into, so it is back".to_owned(),
        })
        .collect()
}

/// A card deleted while it was being sent is owed its deletion under the etag the send left it
/// with.
async fn owe_newer(write: &mut Write, sent: &Entry) -> Result<(), StoreError> {
    let Entry::Person(card) = sent else {
        return Ok(());
    };
    let Some(book) = card.home.book() else {
        return Ok(());
    };
    let owed = contact::gone(write, book).await?;
    if let Some(gone) = owed.into_iter().find(|gone| gone.href == card.id.0) {
        let etag = card.etag.clone();
        contact::put_gone(write, &Gone { etag, ..gone }).await?;
    }
    Ok(())
}

/// Delete on `server` every card of `book` deleted here, each only if it is still the one last
/// seen, and one merged into another only once that one's server has it. One the server changed since, or will not delete, is no longer owed: `book`'s token is
/// dropped, so that the listing after this one brings it back. How many were deleted, and which
/// were not.
pub(super) async fn delete_back(
    server: &dyn Books,
    store: &Store,
    book: &mut AddressBook,
) -> Result<(usize, Vec<Unwritten>), RuntimeError> {
    let owed = contact::gone(&mut store.read().await?, &book.url).await?;
    let mut deleted = 0;
    let mut undone = Vec::new();
    for gone in owed {
        // Its server has yet to take what this one said.
        if gone.into.is_some() {
            continue;
        }
        let why = match server.delete(&gone.href, gone.etag.as_deref()).await? {
            CardDelete::Deleted => {
                let mut write = store.write().await?;
                contact::remove_gone(&mut write, &gone.href).await?;
                write.commit().await?;
                deleted += 1;
                continue;
            }
            CardDelete::Changed => {
                bring_back(store, book, &gone).await?;
                "it changed on the server since, so it was not deleted there and is back".to_owned()
            }
            CardDelete::Refused(status) if refused_for_good(status) => {
                bring_back(store, book, &gone).await?;
                format!("the server does not delete it ({status}), so it is back")
            }
            CardDelete::Refused(status) => refusal(status),
        };
        undone.push(Unwritten {
            name: gone.name,
            why,
        });
    }
    Ok((deleted, undone))
}

/// Owe `gone` no longer, and list the whole book again, which fetches the card once more.
async fn bring_back(
    store: &Store,
    book: &mut AddressBook,
    gone: &Gone,
) -> Result<(), RuntimeError> {
    let mut write = store.write().await?;
    contact::remove_gone(&mut write, &gone.href).await?;
    contact::set_book_token(&mut write, &book.url, None).await?;
    write.commit().await?;
    book.token = None;
    Ok(())
}

/// Record that the server took `sent`, a card it did not have, as `vcard` under `etag`. One
/// edited on the way is on the server and still to be sent; one deleted on the way is owed its
/// deletion.
async fn created(
    store: &Store,
    book: &str,
    sent: &Card,
    etag: Option<String>,
) -> Result<(), RuntimeError> {
    let mut write = store.write().await?;
    match contact::card(&mut write, &sent.id).await? {
        Some(held) if held == *sent => {
            let home = held.home.clone().marked(Edit::Synced);
            contact::put_card(&mut write, &Card { etag, home, ..held }).await?;
            contact::settle_into(&mut write, &sent.id).await?;
        }
        Some(held) if held.home.is_unsent() => {
            let home = held.home.clone().marked(Edit::Edited);
            contact::put_card(&mut write, &Card { etag, home, ..held }).await?;
        }
        Some(_) => {}
        None => {
            if contact::book(&mut write, book).await?.is_some() {
                let gone = Gone {
                    href: sent.id.0.clone(),
                    book: book.to_owned(),
                    name: sent.name.clone(),
                    etag,
                    into: None,
                };
                contact::put_gone(&mut write, &gone).await?;
            }
        }
    }
    write.commit().await?;
    Ok(())
}

/// Create `card`, which the server does not have, there. `None` when it took it, else why not,
/// with the cards that came back for it. A card it will never take stays, on this computer only.
async fn create(
    server: &dyn Books,
    store: &Store,
    book: &str,
    takes: &mut Option<bool>,
    card: &Card,
) -> Result<Option<(String, Vec<Unwritten>)>, RuntimeError> {
    let Home::Book { href, .. } = &card.home else {
        return Ok(None);
    };
    let mut back = Vec::new();
    let text = in_version(server, book, takes, None, card.vcard.clone()).await?;
    let why = match server.create(href, text).await? {
        CardPut::Stored(etag) => {
            created(store, book, card, etag).await?;
            None
        }
        // Something is there already: most likely this card, from a try whose answer was lost.
        // It is sent over what is there, as any edit is.
        CardPut::Changed => {
            let there = Card {
                home: card.home.clone().marked(Edit::Edited),
                ..card.clone()
            };
            back = replace(store, &Entry::Person(card.clone()), Entry::Person(there)).await?;
            Some("the server has a card there already; the next sync sends this over it".to_owned())
        }
        CardPut::Refused(status) if refused_for_good(status) => {
            let mut write = store.write().await?;
            if let Some(held) = contact::card(&mut write, &card.id).await? {
                back = not_taken(make_local(&mut write, book, held).await?);
            }
            write.commit().await?;
            Some(format!(
                "the server does not take it ({status}); it is kept on this computer only"
            ))
        }
        CardPut::Refused(status) => Some(refusal(status)),
    };
    Ok(why.map(|why| (why, back)))
}

/// `text`, a card to send to `book`, in the version its server takes: 4.0 where the card there
/// is 4.0 already (`there`) or the book lists it, else 3.0. The book is asked once, into `takes`,
/// and only when it matters.
async fn in_version(
    server: &dyn Books,
    book: &str,
    takes: &mut Option<bool>,
    there: Option<Version>,
    text: String,
) -> Result<String, RuntimeError> {
    if there == Some(Version::V4_0) {
        return Ok(text);
    }
    let v4 = match *takes {
        Some(v4) => v4,
        None => *takes.insert(server.takes_v4(book).await?),
    };
    Ok(match (v4, vcard::parse(&text).first()) {
        // A text that holds no card goes as it is.
        (true, _) | (false, None) => text,
        (false, Some(card)) => vcard::write_as(card, Version::V3_0),
    })
}

/// The version of the card `text` holds.
fn version_of(text: &str) -> Option<Version> {
    vcard::parse(text).first().map(|card| card.version)
}

/// Send every group and person's card of the book `book` edited here to `server`, each only if
/// its card is still the one just read from it, and mark each one sent as synced. How many were
/// sent, and which were not.
///
/// A card changed between that read and the write is not overwritten blind: it stays edited, and
/// the next sync sends it again. One whose card is not on the server any more went with it, so it
/// is not here to send. A server that refuses a write is reported; the edit is never dropped here.
pub(super) async fn write_back(
    server: &dyn Books,
    store: &Store,
    book: &str,
) -> Result<(usize, Vec<Unwritten>), RuntimeError> {
    let edited = edited(&mut store.read().await?, book).await?;
    let mut written = 0;
    let mut unwritten = Vec::new();
    let mut takes = None;
    for entry in edited {
        if let Entry::Person(card) = &entry
            && card.home.is_unsent()
        {
            match create(server, store, book, &mut takes, card).await? {
                None => written += 1,
                Some((why, back)) => {
                    unwritten.push(Unwritten {
                        name: card.name.clone(),
                        why,
                    });
                    unwritten.extend(back);
                }
            }
            continue;
        }
        let Home::Book { href, .. } = entry.home() else {
            continue;
        };
        let copies = server.cards(book, std::slice::from_ref(href)).await?;
        let Some((etag, text)) = copies
            .into_iter()
            .find_map(|copy| copy.text.map(|text| (copy.etag, text)))
        else {
            continue;
        };
        let there = version_of(&text);
        let card = entry.over(text);
        let card = in_version(server, book, &mut takes, there, card).await?;
        let why = match server.put(href, etag.as_deref(), card.clone()).await? {
            CardPut::Stored(etag) => {
                replace(store, &entry, entry.clone().stored(card, etag)).await?;
                written += 1;
                continue;
            }
            CardPut::Changed => {
                "it changed on the server; the next sync brings that in and sends this again"
                    .to_owned()
            }
            CardPut::Refused(status) => {
                if refused_for_good(status) {
                    unwritten.extend(replace(store, &entry, entry.clone().refused()).await?);
                }
                refusal(status)
            }
        };
        unwritten.push(Unwritten {
            name: entry.name(),
            why,
        });
    }
    Ok((written, unwritten))
}

/// Whether a refused `PUT` will be refused again: any client error but a timeout or a rate
/// limit, such as a read-only book's `403`. The edit it refused is then marked
/// [`mail_store::contact::Edit::Refused`], for a group and a person's card alike, so that it is said once
/// rather than at every sync for ever.
fn refused_for_good(status: u16) -> bool {
    (400..500).contains(&status) && !matches!(status, 408 | 429)
}

/// What is said of an edit the server refused with `status`.
fn refusal(status: u16) -> String {
    if refused_for_good(status) {
        format!(
            "the server does not take it ({status}); it is kept here until the server's card changes"
        )
    } else {
        format!("the server refused it ({status})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_backends::{Answer, BookChanges, CardCopy, Error, FoundBook};
    use mail_store::contact::CardId;

    const BOOK: &str = "https://dav.example.test/book/";

    fn card(name: &str) -> Card {
        Card {
            id: CardId(format!("{BOOK}ada.vcf")),
            name: name.to_owned(),
            addresses: Vec::new(),
            vcard: format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:{name}\r\nEND:VCARD\r\n"),
            uid: None,
            etag: Some("\"1\"".to_owned()),
            home: Home::Book {
                url: BOOK.to_owned(),
                href: format!("{BOOK}ada.vcf"),
                edit: Edit::Edited,
            },
        }
    }

    async fn keep(store: &Store, card: &Card) {
        let mut write = store.write().await.unwrap();
        contact::put_card(&mut write, card).await.unwrap();
        write.commit().await.unwrap();
    }

    /// A server during whose write the person types on.
    struct EditedMeanwhile<'a>(&'a Store);

    impl Books for EditedMeanwhile<'_> {
        fn find<'a>(&'a self, _: &'a str) -> Answer<'a, Result<Vec<FoundBook>, Error>> {
            unreachable!("not asked")
        }

        fn changes<'a>(
            &'a self,
            _: &'a str,
            _: Option<&'a str>,
        ) -> Answer<'a, Result<BookChanges, Error>> {
            unreachable!("not asked")
        }

        fn takes_v4<'a>(&'a self, _: &'a str) -> Answer<'a, Result<bool, Error>> {
            Box::pin(async { Ok(false) })
        }

        fn cards<'a>(
            &'a self,
            _: &'a str,
            wanted: &'a [String],
        ) -> Answer<'a, Result<Vec<CardCopy>, Error>> {
            Box::pin(async {
                Ok(vec![CardCopy {
                    url: wanted[0].clone(),
                    etag: Some("\"1\"".to_owned()),
                    text: Some(card("Ada").vcard),
                }])
            })
        }

        fn put<'a>(
            &'a self,
            _: &'a str,
            _: Option<&'a str>,
            _: String,
        ) -> Answer<'a, Result<CardPut, Error>> {
            Box::pin(async {
                keep(self.0, &card("Ada Lovelace")).await;
                Ok(CardPut::Stored(Some("\"2\"".to_owned())))
            })
        }

        fn create<'a>(&'a self, _: &'a str, _: String) -> Answer<'a, Result<CardPut, Error>> {
            unreachable!("not asked")
        }

        fn delete<'a>(
            &'a self,
            _: &'a str,
            _: Option<&'a str>,
        ) -> Answer<'a, Result<CardDelete, Error>> {
            unreachable!("not asked")
        }
    }

    #[tokio::test]
    async fn an_edit_made_while_the_last_one_is_sent_is_kept_and_still_to_send() {
        let (_dir, store) = mail_store::testing::open().await;
        let mut write = store.write().await.unwrap();
        let book = contact::AddressBook {
            url: BOOK.to_owned(),
            ..Default::default()
        };
        contact::put_book(&mut write, &book).await.unwrap();
        write.commit().await.unwrap();
        keep(&store, &card("Ada L.")).await;

        let server = EditedMeanwhile(&store);
        write_back(&server, &store, BOOK).await.unwrap();

        let mut read = store.read().await.unwrap();
        let held = contact::card(&mut read, &card("").id).await.unwrap();
        assert_eq!(held, Some(card("Ada Lovelace")));
    }
}
