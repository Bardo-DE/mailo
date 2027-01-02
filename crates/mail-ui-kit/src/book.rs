//! The window's questions to the address book, as functions of a store: who to suggest for what
//! was typed, the cards and groups Settings › Contacts lists and edits, and the writes a person
//! makes by hand.
//!
//! Every suggestion goes through [`suggest`], so the To and Cc fields, `@` in the body and the
//! ⌘K menu's People rank the same people in the same order. Import and export are
//! `mail_core::client::contacts`' — the functions `mailo contacts import|export` run — so the window and the
//! command line cannot disagree about what a vCard holds.

use mail_core::client::Client;
use mail_domain::{Address, ParseAddressError};
use std::path::{Path, PathBuf};

use mail_core::client::contacts::groups::{GroupError, Labelled, person_of};
use mail_core::client::contacts::people::{self, Added, Details, MergeError, Merged, PersonError};
use mail_core::client::contacts::{Card, CardId, Group, GroupId};
use mail_logic::editor::Person;

/// How many people a suggestion menu offers.
pub const SUGGESTED: usize = 8;

/// What an exported book is called in the downloads directory.
pub const EXPORT_NAME: &str = "contacts.vcf";

/// The best [`SUGGESTED`] people for `typed`, best first: the client's autocomplete, which never
/// offers the user's own addresses or a no-reply sender they have not written to. Empty `typed`
/// is the top of the book. A client that cannot answer suggests nobody.
pub async fn suggest(client: &Client, typed: &str) -> Vec<Person> {
    client
        .stored()
        .contacts_matching(typed.trim(), SUGGESTED)
        .await
        // A client that cannot answer suggests nobody, as the doc says.
        .unwrap_or_default()
        .iter()
        .map(person_of)
        .collect()
}

/// Stop suggesting `address`, until it is written to again.
pub async fn dismiss(client: &Client, address: &str) -> Result<(), String> {
    client.book().dismiss(address).await.map_err(String::from)
}

/// Suggest `address` again: Undo of [`dismiss`].
pub async fn restore(client: &Client, address: &str) -> Result<(), String> {
    client.book().restore(address).await.map_err(String::from)
}

/// Read a file of contacts, vCard or CSV, into the book, as `mailo contacts import` does. The
/// answer is a sentence for the toast.
pub async fn import(client: &Client, bytes: &[u8]) -> Result<String, String> {
    client
        .book()
        .import(bytes)
        .await
        .map(|done| {
            mail_os::said::contacts::imported(&done)
                .trim()
                .replace('\n', ". ")
        })
        .map_err(String::from)
}

/// Write the book as vCard 4.0 into `dir`, beside anything already there, as
/// `mailo contacts export` writes it. Returns the file written.
pub async fn export(client: &Client, dir: &Path) -> Result<PathBuf, String> {
    let text = client.book().export().await?;
    mail_core::client::attach::write_new(dir, EXPORT_NAME, text.as_bytes()).map_err(String::from)
}

/// Why a card's edit was refused, as a sentence for the page.
fn person_error(error: PersonError) -> String {
    match error {
        PersonError::Empty => mail_ui_model::copy::errors::CONTACT_NEEDS_SOMETHING.to_owned(),
        PersonError::BadAddress(typed) => mail_ui_model::copy::errors::not_an_address(&typed),
        PersonError::Gone => mail_ui_model::copy::errors::CONTACT_GONE.to_owned(),
        PersonError::InBook { name } => mail_ui_model::copy::errors::in_address_book(&name),
        PersonError::ReadOnly { name } => mail_ui_model::copy::errors::in_read_only_book(&name),
        PersonError::Other(why) => why.to_string(),
    }
}

/// Why a group's edit was refused, as a sentence for the page.
fn group_error(error: GroupError) -> String {
    match error {
        GroupError::NoName => mail_ui_model::copy::errors::GROUP_NEEDS_A_NAME.to_owned(),
        GroupError::Gone => mail_ui_model::copy::errors::GROUP_GONE.to_owned(),
        GroupError::InBook { name } => mail_ui_model::copy::errors::in_address_book(&name),
        GroupError::ReadOnly { name } => mail_ui_model::copy::errors::in_read_only_book(&name),
        GroupError::Other(why) => why.to_string(),
    }
}

/// Every card with a word of its name or an address beginning each word of `filter`, by name.
/// A client that cannot answer lists nobody.
pub async fn cards(client: &Client, filter: &str) -> Vec<Card> {
    client.people().listed(filter).await.unwrap_or_else(|why| {
        log::warn!("the cards could not be read: {why}");
        Vec::new()
    })
}

/// One card, `None` when it is gone.
pub async fn card(client: &Client, id: &CardId) -> Option<Card> {
    client.stored().card(id).await.unwrap_or_else(|why| {
        log::warn!("a card could not be read: {why}");
        None
    })
}

/// What `id`'s card says, for its page; an empty card's details when it is gone.
pub async fn details(client: &Client, id: &CardId) -> Details {
    card(client, id)
        .await
        .map(|card| people::details(&card))
        // A card that is gone has empty details, as the doc says.
        .unwrap_or_default()
}

/// Keep `details` as `id`'s card, or as a new card when there is no `id`.
pub async fn keep_card(
    client: &Client,
    id: Option<&CardId>,
    details: &Details,
) -> Result<Card, String> {
    match id {
        Some(id) => client.people().save(id, details).await,
        None => client.people().create(details).await,
    }
    .map_err(person_error)
}

/// The sets of cards that share an address.
pub async fn duplicates(client: &Client) -> Vec<Vec<Card>> {
    client.people().duplicates().await.unwrap_or_else(|why| {
        log::warn!("the duplicate cards could not be looked for: {why}");
        Vec::new()
    })
}

/// Make the cards `ids` one.
pub async fn merge(client: &Client, ids: &[CardId]) -> Result<Merged, String> {
    client
        .people()
        .merge(ids)
        .await
        .map_err(|error| match error {
            MergeError::Fewer => mail_ui_model::copy::errors::MERGE_NEEDS_TWO.to_owned(),
            MergeError::Gone => mail_ui_model::copy::errors::CONTACT_GONE.to_owned(),
            MergeError::ReadOnly { name } => mail_ui_model::copy::errors::in_read_only_book(&name),
            MergeError::Other(why) => why.to_string(),
        })
}

/// Undo a merge.
pub async fn unmerge(client: &Client, done: &Merged) -> Result<(), String> {
    client.people().unmerge(done).await.map_err(String::from)
}

/// Whether `card` can be deleted here. A client that cannot answer offers no deleting.
pub async fn deletable(client: &Client, card: &Card) -> bool {
    client.people().deletable(card).await.unwrap_or_else(|why| {
        log::warn!("whether a card can be deleted could not be read: {why}");
        false
    })
}

/// Delete a card.
pub async fn forget_card(client: &Client, id: &CardId) -> Result<(), String> {
    client.people().forget(id).await.map_err(person_error)
}

/// Add to Contacts: the sender's card, new or already there, and what to say about it.
pub async fn add_sender(
    client: &Client,
    address: &str,
    in_mail: &str,
) -> Result<(CardId, Option<String>), String> {
    match client
        .people()
        .add_sender(address, in_mail)
        .await
        .map_err(person_error)?
    {
        Added::New(card) => Ok((
            card.id,
            Some(mail_ui_model::copy::toasts::added_to_contacts(&card.name)),
        )),
        Added::Already(card) => Ok((card.id, None)),
    }
}

/// The card listing `address`, when one does.
pub async fn card_of(client: &Client, address: &str) -> Option<CardId> {
    client
        .stored()
        .card_of(address)
        .await
        .unwrap_or_else(|why| {
            log::warn!("a sender's card could not be read: {why}");
            None
        })
        .map(|card| card.id)
}

/// The photo a card holds for `address`, as a `data:` URL.
pub async fn photo(client: &Client, address: &str) -> Option<String> {
    client.people().photo_of(address).await
}

/// Every group, by name. A client that cannot answer lists none.
pub async fn every_group(client: &Client) -> Vec<Group> {
    client
        .contacts_groups()
        .listed("")
        .await
        .unwrap_or_else(|why| {
            log::warn!("the groups could not be read: {why}");
            Vec::new()
        })
}

/// One group, `None` when it is gone.
pub async fn group(client: &Client, id: &GroupId) -> Option<Group> {
    client.stored().group(id).await.unwrap_or_else(|why| {
        log::warn!("a group could not be read: {why}");
        None
    })
}

/// A new group of nobody, called `name`.
pub async fn new_group(client: &Client, name: &str) -> Result<Group, String> {
    client
        .contacts_groups()
        .create(name)
        .await
        .map_err(group_error)
}

/// Call the group `id` `name`.
pub async fn rename_group(client: &Client, id: &GroupId, name: &str) -> Result<(), String> {
    client
        .contacts_groups()
        .rename(id, name)
        .await
        .map(drop)
        .map_err(group_error)
}

/// Add `typed`, one address or several, to the group `id`.
pub async fn add_members(client: &Client, id: &GroupId, typed: &str) -> Result<(), String> {
    // Read here first, so that what is not an address is said in the window's words, as a card's
    // is, rather than in the core's.
    if let Err(why) = Address::parse_list(typed) {
        let word = match why {
            ParseAddressError::Empty(word)
            | ParseAddressError::NotAnAddress(word)
            | ParseAddressError::Whitespace(word) => word,
            _ => typed.trim().to_owned(),
        };
        return Err(mail_ui_model::copy::errors::not_an_address(&word));
    }
    client
        .contacts_groups()
        .add(id, typed)
        .await
        .map(drop)
        .map_err(group_error)
}

/// Take the member written `uri` out of the group `id`.
pub async fn remove_member(client: &Client, id: &GroupId, uri: &str) -> Result<(), String> {
    client
        .contacts_groups()
        .remove(id, uri)
        .await
        .map(drop)
        .map_err(group_error)
}

/// Delete a group made here.
pub async fn forget_group(client: &Client, id: &GroupId) -> Result<(), String> {
    client
        .contacts_groups()
        .forget(id)
        .await
        .map_err(group_error)
}

/// Each member of `group` as written, with what to call it: the person it names, the addresses,
/// or the member itself when it names nobody known.
pub async fn members(client: &Client, group: &Group) -> Vec<(String, String)> {
    client
        .contacts_groups()
        .members(group)
        .await
        .into_iter()
        .map(|(uri, labelled)| {
            let said = match labelled {
                Labelled::Named(person) => format!("{} <{}>", person.name, person.address),
                Labelled::Addresses(addresses) => addresses.join(", "),
                Labelled::NotFound => uri.clone(),
            };
            (uri, said)
        })
        .collect()
}

/// The largest picture a card takes: a photo rides in every sync and export of the card.
const PHOTO_LIMIT: usize = 1024 * 1024;

/// A picture file's bytes as the `data:` URL a card's `PHOTO` holds, its type from its name.
pub fn photo_url(name: &str, bytes: &[u8]) -> Result<String, String> {
    use base64::Engine as _;
    let lower = name.to_ascii_lowercase();
    let kind = match lower.rsplit_once('.').map(|(_, ext)| ext) {
        Some("png") => "png",
        Some("jpg" | "jpeg") => "jpeg",
        Some("gif") => "gif",
        Some("webp") => "webp",
        _ => return Err(mail_ui_model::copy::errors::NOT_A_PICTURE.to_owned()),
    };
    if bytes.len() > PHOTO_LIMIT {
        return Err(mail_ui_model::copy::errors::PHOTO_TOO_LARGE.to_owned());
    }
    Ok(format!(
        "data:image/{kind};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}
