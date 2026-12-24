//! The address book beyond what the window asks of the store with [`mail_store::contact::suggest`]:
//! importing and exporting `.vcf` files, and syncing a CardDAV address book.

use crate::account::AccountError;
use mail_logic::contacts::Imported;

use crate::environment::Environment;
use crate::error::CoreError;
use crate::runtime::RuntimeError;
use crate::runtime::books::{self, Books, Dav, Login};
use crate::secrets::ClientRegistry;
use crate::secrets::{Credential, Held, SecretText};
use jiff::Timestamp;
use mail_domain::HttpAuth;
use mail_domain::pim::vcard::{self, Email};
use mail_store::contact;
use mail_store::{Reads, Store, StoreError, Write};
use std::collections::BTreeSet;
use std::sync::Arc;

pub mod groups;
pub mod people;

pub use crate::runtime::books::How;
/// The address book's own types, which a front end names to read and edit it.
pub use mail_store::contact::{
    AddressBook, Card, CardId, Contact, Edit, Group, GroupId, Home, Kind, Origin,
};

impl crate::mail::ContactOps<'_> {
    /// Sync a CardDAV address book (see [`sync`]).
    pub async fn sync(
        &self,
        url: Option<&str>,
        account: Option<&str>,
        user: Option<&str>,
    ) -> Result<Synced, CoreError> {
        let mail = self.0;
        sync(
            mail.store(),
            &mail.roster().await?,
            url,
            account,
            user,
            &SignIn {
                secrets: &mail.vault(),
                env: mail.environment(),
                saved: &mail.saved_clients(),
                now: mail.now(),
            },
        )
        .await
    }
}

/// The contact at `address`, if the book has one.
pub async fn get(reads: &mut impl Reads, address: &str) -> Result<Option<Contact>, CoreError> {
    Ok(contact::get(reads, address).await?)
}

/// The contacts that best match what was typed, best first, or the top of the book.
pub async fn find(
    reads: &mut impl Reads,
    typed: &str,
    limit: usize,
) -> Result<Vec<Contact>, CoreError> {
    Ok(contact::suggest(reads, typed, limit).await?)
}

/// Add a contact by hand, or give an address already in the book this name.
pub async fn add(
    write: &mut Write,
    address: &str,
    name: Option<&str>,
) -> Result<Contact, CoreError> {
    Ok(contact::put(write, address, name, &Origin::Manual).await?)
}

/// Take `address` out of the book.
pub async fn remove(write: &mut Write, address: &str) -> Result<(), CoreError> {
    if contact::remove(write, address).await? {
        Ok(())
    } else {
        Err(CoreError::from(ContactError::NoContact(address.to_owned())))
    }
}

/// Every address on every card in `bytes`, added by hand under the card's name, every
/// `KIND:group` card as a group of this book ([`import_group`]), and every other card kept whole
/// as a person's card of this book ([`people::import_card`]).
pub async fn import(write: &mut Write, bytes: &[u8]) -> Result<Imported, CoreError> {
    let cards = vcard::parse_bytes(bytes);
    let (mut added, mut empty, mut groups, mut people) = (0, 0, 0, 0);
    for card in &cards {
        if card.is_group() {
            import_group(write, card, &cards).await?;
            groups += 1;
        } else if people::import_card(write, card).await? {
            people += 1;
        }
        let addresses = card.addresses_by_preference();
        if card.is_group() && addresses.is_empty() {
            continue;
        }
        if addresses.is_empty() {
            empty += 1;
        }
        let name = card.display_name();
        for address in addresses {
            // One malformed address on a card does not stop the rest of the file. A store that
            // will not write does: counting it as a bad address would report an import that
            // saved nothing as one that worked.
            match contact::put(write, address, name.as_deref(), &Origin::Manual).await {
                Ok(_) => added += 1,
                Err(StoreError::Conflict { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(Imported {
        cards: cards.len(),
        addresses: added,
        groups,
        people,
        empty,
    })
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
        .unwrap_or_else(|| format!("urn:uuid:{}", uuid::Uuid::new_v4()));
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
/// contacts and are left out, as are the user's own.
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
    let mut cards: Vec<vcard::Card> = held
        .flat_map(|text| vcard::parse(&text).into_iter().take(1))
        .collect();
    cards.extend(
        contact::list(reads)
            .await?
            .into_iter()
            .filter(|contact| {
                let theirs = contact.origin != Origin::History || contact.written.count > 0;
                theirs && contact.kind != Kind::Own && !covered.contains(&contact.address)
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

/// One address book after a sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookSync {
    /// The collection's own name, when the server gave one.
    pub name: Option<String>,
    pub url: String,
    pub done: books::Synced,
}

/// What a sync of address books came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Synced {
    /// No URL was given and none was synced before, so there is nothing to go on.
    NothingYet,
    /// Each address book synced, in order.
    Books(Vec<BookSync>),
}

/// What signing in to an address book server draws on: where the secrets are kept, what the
/// program was started with, the OAuth clients earlier sign-ins recorded, and the time.
struct SignIn<'a> {
    secrets: &'a crate::secrets::Vault,
    env: &'a Environment,
    saved: &'a ClientRegistry,
    now: Timestamp,
}

/// Sync the address book at `url`, or every one synced before when there is none, over the
/// secrets it is given: the handle's, or a test's.
async fn sync(
    store: &Store,
    accounts: &mail_logic::accounts::Accounts,
    url: Option<&str>,
    account: Option<&str>,
    user: Option<&str>,
    sign_in: &SignIn<'_>,
) -> Result<Synced, CoreError> {
    let accounts = crate::sync::connected(accounts);
    let http = books::client().map_err(RuntimeError::from)?;
    let mut synced = Vec::new();

    if url.is_none() {
        let books = contact::books(&mut store.read().await?).await?;
        if !books.is_empty() {
            for book in books {
                let owner = accounts
                    .iter()
                    .find(|a| Some(a.id.clone()) == book.account)
                    .ok_or_else(|| CoreError::from(AccountError::Gone))?;
                let base = parse_url(&book.url)?;
                let (dav, _) =
                    open_dav(owner, book.login.as_deref(), Some(&base), &http, sign_in).await?;
                synced.push(sync_one(&dav, store, book, None).await?);
            }
            return Ok(Synced::Books(synced));
        }
        // Nothing synced yet and no address given: there is no server to go to.
        return Ok(Synced::NothingYet);
    }

    let owner = owner_of(&accounts, account)?;
    let start = url.map(parse_url).transpose()?;
    let (dav, start) = open_dav(owner, user, start.as_ref(), &http, sign_in).await?;
    let found = dav.find(start.as_str()).await.map_err(RuntimeError::from)?;
    for collection in found {
        let key = collection.url;
        let mut book = contact::book(&mut store.read().await?, &key)
            .await?
            .unwrap_or(AddressBook {
                url: key,
                ..AddressBook::default()
            });
        book.account = Some(owner.id.clone());
        book.login = user.map(str::to_owned);
        synced.push(sync_one(&dav, store, book, collection.name).await?);
    }
    Ok(Synced::Books(synced))
}

/// The account an address book is kept under: the one named, or the only one.
fn owner_of<'a>(
    accounts: &'a [mail_logic::accounts::Configured],
    account: Option<&str>,
) -> Result<&'a mail_logic::accounts::Configured, CoreError> {
    match account {
        Some(address) => accounts
            .iter()
            .find(|a| a.address.eq_ignore_ascii_case(address))
            .ok_or_else(|| {
                CoreError::from(AccountError::Unknown {
                    address: address.to_owned(),
                    known: Vec::new(),
                })
            }),
        None => match accounts {
            [only] => Ok(only),
            [] => Err(CoreError::from(AccountError::NoAccounts)),
            _ => Err(CoreError::from(AccountError::NotNamed)),
        },
    }
}

/// The session with the address book server of `owner`, and the URL to start from: a client of
/// ours with the credential [`login_for`] finds.
async fn open_dav(
    owner: &mail_logic::accounts::Configured,
    login: Option<&str>,
    start: Option<&url::Url>,
    http: &reqwest::Client,
    sign_in: &SignIn<'_>,
) -> Result<(Dav, url::Url), CoreError> {
    let start = start.ok_or(CoreError::from(ContactError::BookNeedsServer))?;
    let login = login_for(owner, login, sign_in).await?;
    let dav = Dav::new(http.clone(), start, login).map_err(RuntimeError::from)?;
    Ok((dav, start.clone()))
}

async fn sync_one(
    dav: &Dav,
    store: &Store,
    book: AddressBook,
    name: Option<String>,
) -> Result<BookSync, CoreError> {
    let url = book.url.clone();
    let done = books::sync(dav, store, book).await?;
    Ok(BookSync { name, url, done })
}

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

/// How to sign in to an address book kept under `account`.
///
/// With a login of its own, a password: `MAILO_PASSWORD` when set, which is then kept in the
/// keyring, else the one kept there before. Without one, the account's own credential — its
/// OAuth token renewed if need be, or its password under its login.
async fn login_for(
    account: &mail_logic::accounts::Configured,
    login: Option<&str>,
    sign_in: &SignIn<'_>,
) -> Result<Login, CoreError> {
    let SignIn {
        secrets,
        env,
        saved,
        now,
    } = *sign_in;
    if let Some(login) = login {
        let key = crate::secrets::Entry::new(&account.id, crate::secrets::Slot::ContactsPassword);
        let password = match env.password.as_deref() {
            Some(password) if !password.is_empty() => {
                secrets
                    .set(
                        &key,
                        &Credential::Password(SecretText::new(password.to_owned())),
                    )
                    .await?;
                password.to_owned()
            }
            _ => match secrets.get(&key).await {
                Ok(Credential::Password(password)) => password.expose().to_owned(),
                // A keyring that did not answer may hold the password: it is waited for, not
                // asked for again.
                Err(error) => match crate::secrets::SecretTrouble::of_vault(&error) {
                    crate::secrets::SecretTrouble::Unreachable(why) => {
                        return Err(CoreError::from(AccountError::KeyringUnreachable {
                            address: login.to_owned(),
                            why,
                        }));
                    }
                    crate::secrets::SecretTrouble::Absent => {
                        return Err(CoreError::from(AccountError::NoServicePassword {
                            login: login.to_owned(),
                        }));
                    }
                },
                Ok(_) => {
                    return Err(CoreError::from(AccountError::NoServicePassword {
                        login: login.to_owned(),
                    }));
                }
            },
        };
        let password = Credential::Password(SecretText::new(password));
        return Ok(presenting(password, login.to_owned()));
    }
    let stored = secrets
        .get(&crate::secrets::Entry::new(
            &account.id,
            crate::secrets::Slot::IncomingPassword,
        ))
        .await
        .map_err(|e| {
            CoreError::unread_credential(
                &account.address,
                &account.plan.auth,
                crate::secrets::SecretTrouble::of_vault(&e),
            )
        })?;
    match crate::sync::renewed(account, stored, secrets, saved, now).await? {
        // An API key or a key pair is no sign-in.
        Credential::ApiKey(_) => Err(CoreError::from(AccountError::NotASignIn {
            address: account.address.clone(),
        })),
        credential => Ok(presenting(credential, account.plan.username())),
    }
}

/// Presents `credential`: a password under `username`, and any token as a bearer.
fn presenting(credential: Credential, username: String) -> Login {
    Login::new(Arc::new(Held::new(credential)), HttpAuth::Basic, username)
}

/// Why an address book or a contact could not be used as asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ContactError {
    #[error("no contact {0:?}")]
    NoContact(String),
    #[error("an address book needs the address of its server")]
    BookNeedsServer,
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

    #[test]
    fn a_bare_host_is_taken_as_https() {
        assert_eq!(
            parse_url("dav.example.test/book").unwrap().as_str(),
            "https://dav.example.test/book"
        );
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
