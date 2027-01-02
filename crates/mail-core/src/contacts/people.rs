//! People's cards as functions of a store: what a card says, as the address book's editor shows
//! it, and the edits a person makes — a new card, a card changed, a card forgotten, a sender
//! added from their mail — and the photo the reader shows for a sender.
//!
//! A card is kept as vCard ([`Card::vcard`]), and an edit is made onto the card as it is:
//! the fields the editor shows are replaced, and everything else on the card — a birthday, a
//! property nothing here reads, an address's type — stays as it came. A synced card is marked
//! edited, and the next sync of its book writes it back over the etag it came with, and deletes
//! it there when it was deleted here. A card made here goes to the address book set up for new
//! ones, when there is one.
//!
//! The book autocomplete ranks follows: every address a card lists is an entry named as the card
//! is, the user's for a card made here and its book's for a synced one, and an address taken off a
//! card goes back to the mail history that knew it, or away when nothing did.

use crate::error::{CoreError, Logged};
use mail_domain::filter::search_tokens;
use mail_domain::pim::vcard::Details;
use mail_domain::pim::vcard::{self, apply, details_of};
use mail_store::contact::{self, Card, CardId, Contact, Edit, Gone, Home, Origin};
use mail_store::{Reads, StoreError, Write};
use sha2::Digest as _;

/// `card`, whose text is `vcard`, as the store keeps a person's card made here: listed by its
/// display name, else its first address, and named by the `UID` its text gives.
pub(crate) fn person_card(card: &vcard::Card, vcard: String, id: CardId, home: Home) -> Card {
    Card {
        id,
        name: card.list_name(),
        addresses: card.addresses(),
        vcard,
        uid: card.uid.clone(),
        etag: None,
        home,
    }
}

/// Why a change to a card was not made.
#[derive(Debug)]
pub enum PersonError {
    /// A card needs a name or an address.
    Empty,
    /// What was typed for an address is not one.
    BadAddress(String),
    /// There is no such card any more.
    Gone,
    /// A card of a book only read is that book's to delete.
    InBook {
        name: String,
    },
    /// The card's address book is only read.
    ReadOnly {
        name: String,
    },
    Core(CoreError),
}

impl From<CoreError> for PersonError {
    fn from(error: CoreError) -> Self {
        PersonError::Core(error)
    }
}

impl From<StoreError> for PersonError {
    fn from(error: StoreError) -> Self {
        PersonError::Core(error.into())
    }
}

/// The card's text, read.
pub(super) fn parsed(card: &Card) -> vcard::Card {
    vcard::parse(&card.vcard)
        .into_iter()
        .next()
        // An empty card when it does not parse, which an edit then fills.
        .unwrap_or_default()
}

/// What `card` says, for the editor.
pub fn details(card: &Card) -> Details {
    details_of(&parsed(card))
}

/// Every address of `details` checked, or the first that is not one.
fn check(details: &Details) -> Result<(), PersonError> {
    for typed in &details.emails {
        if !typed.trim().is_empty() && mail_logic::contact::learn::normalise(typed).is_none() {
            return Err(PersonError::BadAddress(typed.trim().to_owned()));
        }
    }
    let named = !details.name.trim().is_empty();
    if !named && details.emails.iter().all(|e| e.trim().is_empty()) {
        return Err(PersonError::Empty);
    }
    Ok(())
}

/// The origin a card's addresses have in the book: the user's for one made here, its book's for
/// a synced one.
fn origin_of(home: &Home) -> Origin {
    match home {
        Home::Local => Origin::Manual,
        Home::Book { url, .. } => Origin::Book(format!("carddav:{url}")),
    }
}

/// Bring the book autocomplete ranks in step with `card`, which listed `before`: its addresses
/// named as it is, those new to it suggested again if they had been taken out, and those it no
/// longer lists let go of.
pub(super) async fn follow(
    write: &mut Write,
    card: &Card,
    before: &[String],
) -> Result<(), StoreError> {
    let origin = origin_of(&card.home);
    let name = parsed(card).display_name();
    for address in &card.addresses {
        let theirs = contact::get(write, address).await?;
        // Typed by the user: a synced card does not take the entry over, and the name just
        // saved on it is typed by the user too.
        let typed = theirs.is_some_and(|c| c.origin == Origin::Manual);
        let as_origin = if typed { &Origin::Manual } else { &origin };
        contact::put(write, address, name.as_deref(), as_origin).await?;
        if !before.contains(address) {
            contact::restore(write, address).await?;
        }
    }
    for address in before.iter().filter(|a| !card.addresses.contains(a)) {
        let_go(write, address).await?;
    }
    Ok(())
}

/// Let go of `address`, which a card no longer lists: unless another card does, its entry goes
/// back to the mail history that knew it, or away when nothing did.
async fn let_go(write: &mut Write, address: &str) -> Result<(), StoreError> {
    if contact::card_of(write, address).await?.is_some() {
        return Ok(());
    }
    let Some(held) = contact::get(write, address).await? else {
        return Ok(());
    };
    if held.origin == Origin::History {
        return Ok(());
    }
    if held.written.count == 0 && held.received.count == 0 {
        contact::remove(write, address).await?;
    } else {
        contact::put(write, address, None, &Origin::History).await?;
    }
    Ok(())
}

/// Every card, with a word of its name or an address beginning each word of `filter`, by name.
pub async fn listed(reads: &mut impl Reads, filter: &str) -> Result<Vec<Card>, CoreError> {
    let wanted = search_tokens(filter);
    Ok(contact::cards(reads)
        .await?
        .into_iter()
        .filter(|card| {
            let words: Vec<String> = search_tokens(&card.name)
                .into_iter()
                .chain(card.addresses.iter().flat_map(|a| search_tokens(a)))
                .collect();
            wanted
                .iter()
                .all(|want| words.iter().any(|word| word.starts_with(want.as_str())))
        })
        .collect())
}

/// A new card made here, saying `details`. With an address book set up that can be written to,
/// it is a card of that book ([`contact::book_for_new`]), which the next sync of the book
/// creates on its server; else it stays on this computer.
pub async fn create(write: &mut Write, details: &Details) -> Result<Card, PersonError> {
    check(details)?;
    let name = uuid::Uuid::new_v4();
    let uid = format!("urn:uuid:{name}");
    let home = match contact::book_for_new(write).await? {
        Some(url) => {
            let href = format!("{}/{name}.vcf", url.trim_end_matches('/'));
            Home::Book {
                url,
                href,
                edit: Edit::New,
            }
        }
        None => Home::Local,
    };
    let id = match &home {
        Home::Local => CardId::local(&uid),
        Home::Book { href, .. } => CardId(href.clone()),
    };
    let card = apply(
        vcard::Card {
            uid: Some(uid.clone()),
            ..vcard::Card::new()
        },
        details,
    );
    let person = person_card(&card, vcard::write(&card), id, home);
    contact::put_card(write, &person).await?;
    follow(write, &person, &[]).await?;
    Ok(person)
}

/// The card `id`, changed to say `details`. A synced one is marked edited, so the next sync of
/// its book writes it back.
pub async fn save(write: &mut Write, id: &CardId, details: &Details) -> Result<Card, PersonError> {
    check(details)?;
    let held = contact::card(write, id).await?.ok_or(PersonError::Gone)?;
    if super::read_only(write, &held.home).await? {
        return Err(PersonError::ReadOnly { name: held.name });
    }
    let card = apply(parsed(&held), details);
    let person = Card {
        // What the server last said of the card stays: the edit is sent over it.
        etag: held.etag.clone(),
        ..person_card(
            &card,
            vcard::write(&card),
            id.clone(),
            held.home.clone().changed(),
        )
    };
    contact::put_card(write, &person).await?;
    follow(write, &person, &held.addresses).await?;
    Ok(person)
}

/// Forget a card, and let go of its addresses. One its server has is deleted there by the next
/// sync of its book; one of a book only read is that book's to delete.
pub async fn forget(write: &mut Write, id: &CardId) -> Result<(), PersonError> {
    let held = contact::card(write, id).await?.ok_or(PersonError::Gone)?;
    if let Home::Book { url, href, edit } = &held.home {
        match edit {
            // Never on the server: there is nothing to delete there.
            Edit::New => {}
            Edit::Synced | Edit::Edited | Edit::Refused => {
                if super::read_only(write, &held.home).await? {
                    return Err(PersonError::InBook { name: held.name });
                }
                let gone = Gone {
                    href: href.clone(),
                    book: url.clone(),
                    name: held.name.clone(),
                    etag: held.etag.clone(),
                    into: None,
                };
                contact::put_gone(write, &gone).await?;
            }
        }
    }
    // What was merged into it goes with it, as the person asked.
    contact::settle_into(write, id).await?;
    contact::remove_card(write, id).await?;
    for address in &held.addresses {
        let_go(write, address).await?;
    }
    Ok(())
}

/// Whether [`forget`] deletes `card`: every card but one its server has in a book only read.
pub async fn deletable(reads: &mut impl Reads, card: &Card) -> Result<bool, CoreError> {
    Ok(card.home.is_unsent() || !super::read_only(reads, &card.home).await?)
}

/// What Add to Contacts came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    /// A new card, for a sender nobody's card listed.
    New(Card),
    /// The card that already lists the sender, left as it was.
    Already(Card),
}

/// A card for the sender of a message, `name` at `address`, unless a card lists them already.
/// The name is the book's when the book has one, else the mail's.
pub async fn add_sender(
    write: &mut Write,
    address: &str,
    name: &str,
) -> Result<Added, PersonError> {
    if let Some(held) = contact::card_of(write, address).await? {
        return Ok(Added::Already(held));
    }
    let known = contact::get(write, address)
        .await?
        .and_then(|contact: Contact| contact.name);
    let name = known.as_deref().unwrap_or(name);
    create(write, &Details::of(name, address))
        .await
        .map(Added::New)
}

/// The photo to show for `address`: its card's, when it has one written into the card. A
/// photo the card only links to is not fetched: that would tell its host the mail was read.
pub async fn photo_of(reads: &mut impl Reads, address: &str) -> Option<String> {
    let card = contact::card_of(reads, address)
        .await
        .or_log("a sender's card could not be read")
        .flatten()?;
    parsed(&card)
        .photo
        .filter(|photo| photo.starts_with("data:image/"))
}

/// The `UID` for a card that came with none, by what it says: the same card imported again is the
/// one already here.
pub(crate) fn uid_of(card: &str) -> String {
    let digest = sha2::Sha256::digest(card.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    format!(
        "urn:uuid:{}",
        uuid::Builder::from_custom_bytes(bytes).into_uuid()
    )
}

/// What importing one card came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kept {
    /// A card the book did not have.
    Added,
    /// One it had under the same `UID`, saying something else, replaced.
    Updated,
    /// One it had already, word for word.
    Held,
    /// It says neither a name nor an address: not kept.
    Nothing,
}

/// `card` as a person's card made here, for an import: its `UID` kept, or one given it, and a
/// card imported before with that `UID` replaced. A card that says nothing — no name, no
/// address — is not kept.
pub(crate) async fn import_card(write: &mut Write, card: &vcard::Card) -> Result<Kept, StoreError> {
    if card.display_name().is_none() && card.addresses().is_empty() {
        return Ok(Kept::Nothing);
    }
    let unnamed = vcard::write(card);
    let mut card = card.clone();
    let uid = card.uid.get_or_insert_with(|| uid_of(&unnamed)).clone();
    let id = CardId::local(&uid);
    // A re-import replaces its own card; the addresses it no longer lists are let go of.
    let held = contact::card(write, &id).await?;
    let person = person_card(&card, vcard::write(&card), id, Home::Local);
    let kept = match &held {
        None => Kept::Added,
        Some(held) if held.vcard == person.vcard => Kept::Held,
        Some(_) => Kept::Updated,
    };
    let before = held
        .map(|held| held.addresses)
        // A card not held lists no addresses.
        .unwrap_or_default();
    contact::put_card(write, &person).await?;
    for address in before.iter().filter(|a| !person.addresses.contains(a)) {
        let_go(write, address).await?;
    }
    Ok(kept)
}

#[cfg(test)]
mod tests;
