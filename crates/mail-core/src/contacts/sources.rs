//! Keeping the address book in step with the servers that have contacts.
//!
//! Each thing kept in step is a [`Source`]: an account's own provider (Google over CardDAV,
//! Microsoft through Graph, both read only), or a CardDAV server at an address a person gave.
//! A source is tried when it is due ([`due`]): every [`EVERY`] while it works, sooner and then
//! ever later after a failure, and rarely while it waits on the person. The scheduler asks after
//! each mail pass ([`refresh_due`]), so contacts have no timer of their own, and a source is
//! claimed in the store before it is tried, so no two passes or processes try it at once.

use super::{ContactError, parse_url};
use crate::account::AccountError;
use crate::error::CoreError;
use crate::mail::{ContactOps, Mail};
use crate::runtime::error::Logged;
use crate::runtime::{RuntimeError, books};
use crate::sync::SyncError;
use jiff::Timestamp;
use mail_auth::{Credential, Held, SecretText};
use mail_backends::carddav::{CardDavFailure, Dav};
use mail_backends::graph::{Client, GraphContacts, GraphError};
use mail_backends::{Books, Login};
use mail_domain::providers::Contacts;
use mail_domain::{AccountId, AuthPlan, HttpAuth, Retry, Retryable};
use mail_logic::accounts::Configured;
use mail_store::contact::{self, AddressBook, Card, CardId, Failure, Home, Origin};
use mail_store::contact::{GroupId, Source, SourceKind};
use mail_store::{Store, Write};
use std::sync::Arc;
use std::time::Duration;

/// How often a source that works is synced. Contacts change a few times a day at most, a sync
/// that finds nothing is one request a book, Google throttles clients that poll often, and Sync
/// Now is there for whoever cannot wait.
pub const EVERY: Duration = Duration::from_secs(3600);

/// The wait after a first failure, doubled after each further one up to [`SELDOM`].
const RETRY: Duration = Duration::from_secs(300);

/// The longest wait, and the wait while a source needs the person: it is tried now and then all
/// the same, for what was mended elsewhere.
const SELDOM: Duration = Duration::from_secs(6 * 3600);

/// How long a claim on a source holds if whoever took it never says how it went.
const CLAIM: Duration = Duration::from_secs(15 * 60);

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

/// Whether the contacts a removed source brought stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnRemove {
    /// Stay, as cards made here.
    Keep,
    /// Go, with the books.
    Remove,
}

/// What a removal is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A source, with its books.
    Source(String),
    /// A book nothing keeps in step any more.
    Book(String),
}

/// Whether `source` is to be tried at `now`.
pub fn due(source: &Source, now: Timestamp) -> bool {
    if !source.enabled {
        return false;
    }
    let Some(ran) = source.ran_at else {
        return true;
    };
    let wait = match &source.failure {
        None => EVERY,
        Some((Failure::SignIn | Failure::Permission, _)) => SELDOM,
        Some(_) => mail_domain::retry::backoff(source.failures, RETRY, SELDOM),
    };
    // A time ahead of the clock is a clock set back: not due until it catches up by the wait.
    now.duration_since(ran).unsigned_abs() >= wait
}

/// The CardDAV or Graph contacts of `account`, when its provider offers them and it signs in with
/// that provider.
pub(crate) fn offered<'a>(mail: &'a Mail, account: &Configured) -> Option<&'a Contacts> {
    let AuthPlan::OAuth { issuer, .. } = &account.plan.auth else {
        return None;
    };
    mail.providers().by_issuer(issuer)?.contacts.as_ref()
}

/// Sync every source that is due among `account`'s own and those that belong to no account: what
/// the scheduler asks after a pass of `account`. Each failure is recorded on its source.
pub async fn refresh_due(mail: &Mail, account: &AccountId) {
    let now = mail.now();
    let listed = async {
        let mut read = mail.store().read().await?;
        contact::sources(&mut read).await
    }
    .await
    .or_log_default("the address books could not be read");
    for source in listed {
        if source.account().is_some_and(|owner| owner != account) || !due(&source, now) {
            continue;
        }
        match run(mail, &source).await {
            // Someone else is syncing it.
            Ok(_) | Err(CoreError::Contact(ContactError::Busy)) => {}
            Err(why) => log::warn!("contacts could not be synced: {why}"),
        }
    }
}

impl ContactOps<'_> {
    /// Sync the address book at `url`, keeping it from now on, or every one kept before when
    /// there is no `url`.
    pub async fn sync(
        &self,
        url: Option<&str>,
        account: Option<&str>,
        user: Option<&str>,
    ) -> Result<Synced, CoreError> {
        let mail = self.0;
        let Some(url) = url else {
            let listed = contact::sources(&mut mail.store().read().await?).await?;
            if listed.is_empty() {
                return Ok(Synced::NothingYet);
            }
            let mut synced = Vec::new();
            let roster = mail.roster().await?;
            // A paused account's books wait for it, and keep no other from being synced.
            let waits = |source: &Source| {
                source
                    .account()
                    .is_some_and(|owner| crate::sync::unpaused(&roster, owner).is_err())
            };
            for source in listed
                .iter()
                .filter(|source| source.enabled && !waits(source))
            {
                synced.extend(run(mail, source).await?);
            }
            return Ok(Synced::Books(synced));
        };
        let roster = mail.roster().await?;
        let accounts = crate::sync::connected(&roster);
        let owner = owner_of(&accounts, account)?;
        crate::sync::unpaused(&roster, &owner.id)?;
        let start = parse_url(url)?;
        let listed = contact::sources(&mut mail.store().read().await?).await?;
        // The same address again, or one of its books: the source that keeps it already.
        let mut id = None;
        for source in &listed {
            if matches!(&source.kind, SourceKind::Server { url, account, .. }
                if *url == start.to_string() && account.as_ref() == Some(&owner.id))
            {
                id = Some(source.id.clone());
            }
        }
        if id.is_none() {
            id = contact::book(&mut mail.store().read().await?, start.as_str())
                .await?
                .and_then(|held| held.source);
        }
        // A server not kept yet has no password here: another's is never tried on it.
        let kept = match &id {
            Some(id) => server_keys(id, Some(&owner.id))?,
            None => Vec::new(),
        };
        let found = find(mail, Some(owner), &kept, user, &start).await?;
        let kind = SourceKind::Server {
            url: start.to_string(),
            account: Some(owner.id.clone()),
            login: user.map(str::to_owned),
        };
        for (book, _) in &found {
            if id.is_none() {
                id = contact::book(&mut mail.store().read().await?, book)
                    .await?
                    .and_then(|held| held.source);
            }
        }
        let source = new_source(id.unwrap_or_else(new_id), kind);
        // Kept once the server has taken it.
        if user.is_some()
            && let Some(password) = typed_password(mail)
        {
            mail.vault()
                .set(&secret_key(&source.id)?, &password)
                .await?;
        }
        let mut write = mail.store().write().await?;
        contact::put_source(&mut write, &source).await?;
        for (url, name) in found {
            // A book not held yet starts empty.
            let held = contact::book(&mut write, &url).await?.unwrap_or_default();
            contact::put_book(
                &mut write,
                &AddressBook {
                    url,
                    account: Some(owner.id.clone()),
                    login: user.map(str::to_owned),
                    name: name.or(held.name),
                    source: Some(source.id.clone()),
                    ..held
                },
            )
            .await?;
        }
        write.commit().await?;
        Ok(Synced::Books(run(mail, &source).await?))
    }

    /// Sync the source `id` now, due or not.
    pub async fn sync_source(&self, id: &str) -> Result<Vec<BookSync>, CoreError> {
        let source = contact::source(&mut self.0.store().read().await?, id)
            .await?
            .ok_or(CoreError::from(ContactError::NoSource))?;
        run(self.0, &source).await
    }

    /// Add the CardDAV server at `url` on its own, signed in to as `user`. Nothing is kept
    /// unless an address book is found there with that password. A server kept already at that
    /// address under that login is given the password instead.
    pub async fn add_server(
        &self,
        url: &str,
        user: &str,
        password: SecretText,
    ) -> Result<(), CoreError> {
        let mail = self.0;
        let start = parse_url(url)?;
        let login = presenting(Credential::Password(password.clone()), user.to_owned());
        let dav = dav(&start, login)?;
        let found = dav.find(start.as_str()).await.map_err(RuntimeError::from)?;
        if found.is_empty() {
            return Err(ContactError::NoBook.into());
        }
        let there = contact::sources(&mut mail.store().read().await?)
            .await?
            .into_iter()
            .find(|source| {
                matches!(&source.kind, SourceKind::Server { url, login, .. }
                    if *url == start.to_string() && login.as_deref() == Some(user))
            });
        let source = match there {
            Some(held) => Source {
                enabled: true,
                ..held
            },
            None => new_source(
                new_id(),
                SourceKind::Server {
                    url: start.to_string(),
                    account: None,
                    login: Some(user.to_owned()),
                },
            ),
        };
        let key = secret_key(&source.id)?;
        mail.vault()
            .set(&key, &Credential::Password(password))
            .await?;
        let mut write = mail.store().write().await?;
        contact::put_source(&mut write, &source).await?;
        for book in found {
            let held = contact::book(&mut write, &book.url)
                .await?
                .unwrap_or_default(); // a book not held yet starts empty
            contact::put_book(
                &mut write,
                &AddressBook {
                    url: book.url,
                    login: Some(user.to_owned()),
                    name: book.name,
                    source: Some(source.id.clone()),
                    read_only: false,
                    ..held
                },
            )
            .await?;
        }
        write.commit().await?;
        // The server is added either way; how the first sync went is on its row.
        if let Err(why) = run(mail, &source).await {
            log::warn!("the first sync of an added address book failed: {why}");
        }
        Ok(())
    }

    /// Stop keeping `target` and forget its password; its contacts stay or go.
    pub async fn remove_book(&self, target: &Target, contacts: OnRemove) -> Result<(), CoreError> {
        remove(self.0.store(), &self.0.vault(), target, contacts).await
    }
}

/// [`ContactOps::remove_book`], over the secrets given.
pub async fn remove(
    store: &Store,
    secrets: &mail_auth::Vault,
    target: &Target,
    contacts: OnRemove,
) -> Result<(), CoreError> {
    let mut read = store.read().await?;
    let books = contact::books(&mut read).await?;
    let listed = contact::sources(&mut read).await?;
    drop(read);
    // The password first: one left in the keyring that nothing names is never found again.
    if let Target::Source(id) = target
        && let Some(source) = listed.iter().find(|source| source.id == *id)
        && let SourceKind::Server {
            account,
            login: Some(_),
            ..
        } = &source.kind
    {
        let mut keys = vec![secret_key(id)?];
        // A password may be kept under the account, for every source added under it that has
        // none of its own: it goes with the last of them.
        if let Some(account) = account {
            let shared = listed.iter().any(|other| {
                other.id != *id
                    && matches!(&other.kind, SourceKind::Server { account: Some(theirs), login: Some(_), .. }
                            if theirs == account)
            });
            if !shared {
                keys.push(mail_auth::Entry::new(
                    account,
                    mail_auth::Slot::ContactsPassword,
                ));
            }
        }
        for key in keys {
            match secrets.delete(&key).await {
                Ok(()) | Err(mail_auth::VaultError::NotFound) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    let gone = books.into_iter().filter(|book| match target {
        Target::Source(id) => book.source.as_ref() == Some(id),
        Target::Book(url) => book.url == *url,
    });
    let mut write = store.write().await?;
    for book in gone {
        match contacts {
            OnRemove::Keep => keep_contacts(&mut write, &book.url).await?,
            OnRemove::Remove => discard(&mut write, &book.url).await?,
        }
        contact::remove_book(&mut write, &book.url).await?;
    }
    if let Target::Source(id) = target {
        contact::remove_source(&mut write, id).await?;
    }
    write.commit().await?;
    Ok(())
}

/// What contacts of the book at `url` are stored under.
fn origin(url: &str) -> String {
    format!("carddav:{url}")
}

/// Every card and group of the book at `url`, made a card made here, and its addresses the
/// person's own entries.
async fn keep_contacts(write: &mut Write, url: &str) -> Result<(), CoreError> {
    let from = Origin::Book(origin(url));
    for card in contact::cards_in_book(write, url).await? {
        let uid = card
            .uid
            .clone()
            .unwrap_or_else(|| format!("urn:uuid:{}", uuid::Uuid::new_v4()));
        // A card made here under the same `UID` is left as it is.
        let id = match contact::card(write, &CardId::local(&uid)).await? {
            Some(_) => CardId::local(&format!("urn:uuid:{}", uuid::Uuid::new_v4())),
            None => CardId::local(&uid),
        };
        contact::remove_card(write, &card.id).await?;
        for address in &card.addresses {
            let held = contact::get(write, address).await?;
            if held.is_some_and(|held| held.origin == from) {
                contact::put(write, address, None, &Origin::Manual).await?;
            }
        }
        contact::put_card(
            write,
            &Card {
                id,
                uid: Some(uid),
                etag: None,
                home: Home::Local,
                ..card
            },
        )
        .await?;
    }
    for group in contact::groups(write).await? {
        if group.home.book() != Some(url) {
            continue;
        }
        let uid = group
            .uid
            .clone()
            .unwrap_or_else(|| format!("urn:uuid:{}", uuid::Uuid::new_v4()));
        contact::remove_group(write, &group.id).await?;
        contact::put_group(
            write,
            &contact::Group {
                id: GroupId::local(&uid),
                uid: Some(uid),
                etag: None,
                home: Home::Local,
                ..group
            },
        )
        .await?;
    }
    Ok(())
}

/// Every card and group of the book at `url` gone, and the addresses only it listed let go of.
async fn discard(write: &mut Write, url: &str) -> Result<(), CoreError> {
    let mut hrefs: Vec<String> = contact::cards_in_book(write, url)
        .await?
        .into_iter()
        .map(|card| card.id.0)
        .collect();
    hrefs.extend(
        contact::groups(write)
            .await?
            .into_iter()
            .filter(|group| group.home.book() == Some(url))
            .map(|group| group.id.0),
    );
    books::drop_cards(write, url, &origin(url), &hrefs).await?;
    Ok(())
}

/// A new source, on, never tried.
pub(crate) fn new_source(id: String, kind: SourceKind) -> Source {
    Source {
        id,
        kind,
        enabled: true,
        ran_at: None,
        done_at: None,
        failure: None,
        failures: 0,
    }
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Where a server source's password is looked for: under its own id, and then, for one added
/// under `account`, under the account, where earlier versions of mailo kept it.
fn server_keys(id: &str, account: Option<&AccountId>) -> Result<Vec<mail_auth::Entry>, CoreError> {
    let mut keys = vec![secret_key(id)?];
    keys.extend(
        account.map(|account| mail_auth::Entry::new(account, mail_auth::Slot::ContactsPassword)),
    );
    Ok(keys)
}

/// Where a server source's password is kept: under its own id.
pub(crate) fn secret_key(id: &str) -> Result<mail_auth::Entry, CoreError> {
    let key = uuid::Uuid::parse_str(id).map_err(|_| CoreError::from(ContactError::NoSource))?;
    Ok(mail_auth::Entry::new(
        &mail_domain::id::account_id_from_uuid(key),
        mail_auth::Slot::ContactsPassword,
    ))
}

/// Sync one source and record how it went.
async fn run(mail: &Mail, source: &Source) -> Result<Vec<BookSync>, CoreError> {
    let now = mail.now();
    let till = now.checked_add(CLAIM).unwrap_or(Timestamp::MAX);
    let mut write = mail.store().write().await?;
    let taken = contact::claim_source(&mut write, &source.id, now, till).await?;
    write.commit().await?;
    if !taken {
        return Err(ContactError::Busy.into());
    }
    let done = sync_source(mail, source).await;
    let failed = done
        .as_ref()
        .err()
        .map(|why| (failure(why), why.to_string()));
    let mut write = mail.store().write().await?;
    contact::source_ran(
        &mut write,
        &source.id,
        mail.now(),
        failed
            .as_ref()
            .map(|(failure, why)| (*failure, why.as_str())),
    )
    .await?;
    write.commit().await?;
    done
}

/// What a failed sync asks of the person.
fn failure(error: &CoreError) -> Failure {
    match error {
        CoreError::Contact(ContactError::NotPermitted) => return Failure::Permission,
        CoreError::Account(AccountError::KeyringUnreachable { .. }) => return Failure::Keyring,
        CoreError::Account(
            AccountError::NoCredential { .. } | AccountError::NoServicePassword { .. },
        ) => return Failure::SignIn,
        CoreError::Runtime(RuntimeError::CardDav(CardDavFailure::Refused {
            status: 403, ..
        })) => return Failure::Permission,
        CoreError::Runtime(RuntimeError::Graph(GraphError::Refused(refused)))
            if refused.status == 403 =>
        {
            return Failure::Permission;
        }
        _ => {}
    }
    match error.retry() {
        Retry::NeedsReauth => Failure::SignIn,
        Retry::After(_) => Failure::Unreachable,
        _ => match error {
            CoreError::Runtime(RuntimeError::CardDav(_) | RuntimeError::Graph(_))
            | CoreError::Contact(ContactError::NoBook)
            | CoreError::Sync(SyncError::Pass { .. }) => Failure::Refused,
            _ => Failure::Other,
        },
    }
}

/// A session with the CardDAV server at `start`.
fn dav(start: &url::Url, login: Login) -> Result<Dav, CoreError> {
    let http = mail_backends::carddav::client().map_err(RuntimeError::from)?;
    Ok(Dav::new(http, start, login).map_err(RuntimeError::from)?)
}

/// Presents `credential`: a password under `username`, and any token as a bearer.
fn presenting(credential: Credential, username: String) -> Login {
    Login::new(Arc::new(Held::new(credential)), HttpAuth::Basic, username)
}

/// The address books reachable from `start`, by URL and name.
async fn find(
    mail: &Mail,
    owner: Option<&Configured>,
    kept: &[mail_auth::Entry],
    user: Option<&str>,
    start: &url::Url,
) -> Result<Vec<(String, Option<String>)>, CoreError> {
    let login = login_for(mail, owner, kept, user, typed_password(mail)).await?;
    let found = dav(start, login)?
        .find(start.as_str())
        .await
        .map_err(RuntimeError::from)?;
    Ok(found
        .into_iter()
        .map(|book| (book.url, book.name))
        .collect())
}

/// `MAILO_PASSWORD`, the command line's way to give a password, when it is set to one.
fn typed_password(mail: &Mail) -> Option<Credential> {
    mail.environment()
        .password
        .as_deref()
        .filter(|password| !password.is_empty())
        .map(|password| Credential::Password(SecretText::new(password.to_owned())))
}

/// The account a source is under, as configured now.
async fn configured(mail: &Mail, account: &AccountId) -> Result<Configured, CoreError> {
    crate::sync::reached(mail.store(), &mail.roster().await?, account).await
}

async fn sync_source(mail: &Mail, source: &Source) -> Result<Vec<BookSync>, CoreError> {
    let held: Vec<AddressBook> = contact::books(&mut mail.store().read().await?)
        .await?
        .into_iter()
        .filter(|book| book.source.as_ref() == Some(&source.id))
        .collect();
    match &source.kind {
        SourceKind::Account(account) => {
            let owner = configured(mail, account).await?;
            let service = offered(mail, &owner).ok_or(ContactError::NotOffered)?;
            match &service.carddav {
                Some(start) => google_like(mail, source, &owner, service, start, held).await,
                None => graph(mail, source, &owner, service, held).await,
            }
        }
        SourceKind::Server {
            url,
            account,
            login,
        } => {
            let owner = match account {
                Some(account) => Some(configured(mail, account).await?),
                None => None,
            };
            let kept = server_keys(&source.id, account.as_ref())?;
            let start = parse_url(url)?;
            let signed = login_for(mail, owner.as_ref(), &kept, login.as_deref(), None).await?;
            let server = dav(&start, signed)?;
            let books = match held.is_empty() {
                false => held,
                true => server
                    .find(start.as_str())
                    .await
                    .map_err(RuntimeError::from)?
                    .into_iter()
                    .map(|found| AddressBook {
                        url: found.url,
                        account: account.clone(),
                        login: login.clone(),
                        name: found.name,
                        source: Some(source.id.clone()),
                        ..AddressBook::default()
                    })
                    .collect(),
            };
            let mut synced = Vec::new();
            for book in books {
                synced.push(sync_one(&server, mail.store(), book).await?);
            }
            Ok(synced)
        }
    }
}

/// An account's contacts over CardDAV, read only.
async fn google_like(
    mail: &Mail,
    source: &Source,
    owner: &Configured,
    service: &Contacts,
    start: &str,
    held: Vec<AddressBook>,
) -> Result<Vec<BookSync>, CoreError> {
    let credential = account_credential(mail, owner).await?;
    // A sign-in that says what it was granted, and not this, would only be refused.
    if let Credential::OAuth {
        granted: Some(granted),
        ..
    } = &credential
        && !granted.contains(&service.scope)
    {
        return Err(ContactError::NotPermitted.into());
    }
    let start = parse_url(start)?;
    let server = dav(&start, presenting(credential, owner.plan.username()))?;
    let mut all = held;
    if all.is_empty() {
        all = server
            .find(start.as_str())
            .await
            .map_err(RuntimeError::from)?
            .into_iter()
            .map(|found| account_book(source, owner, found.url, found.name))
            .collect();
    }
    let mut synced = Vec::new();
    for book in all {
        synced.push(sync_one(&server, mail.store(), book).await?);
    }
    Ok(synced)
}

/// An account's contact folders through Graph, read only.
async fn graph(
    mail: &Mail,
    source: &Source,
    owner: &Configured,
    service: &Contacts,
    held: Vec<AddressBook>,
) -> Result<Vec<BookSync>, CoreError> {
    let token = super::consent::graph_token(mail, owner, service).await?;
    let client = Client::new(Arc::new(Held::new(token))).map_err(RuntimeError::from)?;
    graph_books(
        mail.store(),
        &GraphContacts::new(client),
        source,
        owner,
        held,
    )
    .await
}

/// Sync every folder `server` lists and every one held. A held folder that is no longer listed
/// and is not there to ask goes, with its contacts.
async fn graph_books(
    store: &Store,
    server: &dyn Books,
    source: &Source,
    owner: &Configured,
    held: Vec<AddressBook>,
) -> Result<Vec<BookSync>, CoreError> {
    let found = server.find("").await.map_err(RuntimeError::from)?;
    let mut all: Vec<AddressBook> = found
        .iter()
        .map(|folder| {
            let mut book = held
                .iter()
                .find(|book| book.url == folder.url)
                .cloned()
                .unwrap_or_else(|| account_book(source, owner, folder.url.clone(), None));
            book.name = folder.name.clone();
            book.source = Some(source.id.clone());
            book
        })
        .collect();
    let unlisted: Vec<AddressBook> = held
        .into_iter()
        .filter(|book| !found.iter().any(|folder| folder.url == book.url))
        .collect();
    let mut synced = Vec::new();
    for book in all.drain(..) {
        synced.push(sync_one(server, store, book).await?);
    }
    for book in unlisted {
        let url = book.url.clone();
        match sync_one(server, store, book).await {
            Ok(done) => synced.push(done),
            Err(CoreError::Runtime(RuntimeError::Graph(GraphError::Refused(refused))))
                if refused.status == 404 =>
            {
                let mut write = store.write().await?;
                discard(&mut write, &url).await?;
                contact::remove_book(&mut write, &url).await?;
                write.commit().await?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(synced)
}

fn account_book(
    source: &Source,
    owner: &Configured,
    url: String,
    name: Option<String>,
) -> AddressBook {
    AddressBook {
        url,
        account: Some(owner.id.clone()),
        name,
        source: Some(source.id.clone()),
        read_only: true,
        ..AddressBook::default()
    }
}

async fn sync_one(
    server: &dyn Books,
    store: &Store,
    book: AddressBook,
) -> Result<BookSync, CoreError> {
    let (url, name) = (book.url.clone(), book.name.clone());
    let done = books::sync(server, store, book).await?;
    Ok(BookSync { name, url, done })
}

/// The account an address book is kept under: the one named, or the only one.
fn owner_of<'a>(
    accounts: &'a [Configured],
    account: Option<&str>,
) -> Result<&'a Configured, CoreError> {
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

/// The account's own sign-in, renewed if need be.
pub(crate) async fn account_credential(
    mail: &Mail,
    account: &Configured,
) -> Result<Credential, CoreError> {
    let secrets = mail.vault();
    let stored = secrets
        .get(&mail_auth::Entry::new(
            &account.id,
            mail_auth::Slot::IncomingPassword,
        ))
        .await
        .map_err(|e| {
            CoreError::unread_credential(
                &account.address,
                &account.plan.auth,
                mail_auth::SecretTrouble::of_vault(&e),
            )
        })?;
    crate::sync::renewed(account, stored, &secrets, &mail.saved_clients(), mail.now()).await
}

/// How to sign in to a CardDAV server.
///
/// With a login of its own, a password: `typed` when one is given, else the first one kept in
/// `kept`. Nothing is stored here. Without a login, `owner`'s own credential.
async fn login_for(
    mail: &Mail,
    owner: Option<&Configured>,
    kept: &[mail_auth::Entry],
    login: Option<&str>,
    typed: Option<Credential>,
) -> Result<Login, CoreError> {
    let Some(login) = login else {
        let owner = owner.ok_or(CoreError::from(AccountError::Gone))?;
        return match account_credential(mail, owner).await? {
            // An API key or a key pair is no sign-in.
            Credential::ApiKey(_) => Err(CoreError::from(AccountError::NotASignIn {
                address: owner.address.clone(),
            })),
            credential => Ok(presenting(credential, owner.plan.username())),
        };
    };
    if let Some(credential) = typed {
        return Ok(presenting(credential, login.to_owned()));
    }
    let secrets = mail.vault();
    for entry in kept {
        match secrets.get(entry).await {
            Ok(credential @ Credential::Password(_)) => {
                return Ok(presenting(credential, login.to_owned()));
            }
            Ok(_) => break,
            // A keyring that did not answer may hold the password: it is waited for, not asked
            // for again.
            Err(error) => match mail_auth::SecretTrouble::of_vault(&error) {
                mail_auth::SecretTrouble::Unreachable(why) => {
                    return Err(CoreError::from(AccountError::KeyringUnreachable {
                        address: login.to_owned(),
                        why,
                    }));
                }
                mail_auth::SecretTrouble::Absent => {}
            },
        }
    }
    Err(CoreError::from(AccountError::NoServicePassword {
        login: login.to_owned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_is_tried_hourly_backs_off_and_waits_on_the_person() {
        let at = |seconds| Timestamp::from_second(seconds).unwrap();
        let mut source = new_source(new_id(), SourceKind::Account(account()));
        assert!(due(&source, at(0)));
        source.ran_at = Some(at(0));
        assert!(!due(&source, at(3599)) && due(&source, at(3600)));
        source.failure = Some((Failure::Unreachable, String::new()));
        for (failures, wait) in [(1, 300), (3, 1200), (30, 6 * 3600)] {
            source.failures = failures;
            assert!(
                !due(&source, at(wait - 1)) && due(&source, at(wait)),
                "{failures}"
            );
        }
        source.failure = Some((Failure::Permission, String::new()));
        assert!(!due(&source, at(3600)));
        source.enabled = false;
        assert!(!due(&source, at(1_000_000)));
    }

    #[tokio::test]
    async fn removing_an_address_book_forgets_its_password() {
        let (_dir, store) = mail_store::testing::open().await;
        let secrets = mail_auth::Vault::in_memory();
        let source = new_source(
            new_id(),
            SourceKind::Server {
                url: "https://dav.example.test/".to_owned(),
                account: None,
                login: Some("ada".to_owned()),
            },
        );
        let key = secret_key(&source.id).unwrap();
        let password = Credential::Password(SecretText::new("secret".to_owned()));
        secrets.set(&key, &password).await.unwrap();
        let mut write = store.write().await.unwrap();
        contact::put_source(&mut write, &source).await.unwrap();
        write.commit().await.unwrap();

        let target = Target::Source(source.id.clone());
        remove(&store, &secrets, &target, OnRemove::Keep)
            .await
            .unwrap();

        assert!(matches!(
            secrets.get(&key).await,
            Err(mail_auth::VaultError::NotFound)
        ));
        let mut read = store.read().await.unwrap();
        assert!(contact::sources(&mut read).await.unwrap().is_empty());
    }

    /// Two servers under one account keep a password each, and the one an earlier version kept
    /// under the account is read after a source's own, and goes with the last of them.
    #[tokio::test]
    async fn each_server_under_an_account_has_a_password_of_its_own() {
        let (_dir, store) = mail_store::testing::open().await;
        mail_store::testing::add(&store, &account(), "ada@example.test").await;
        let secrets = mail_auth::Vault::in_memory();
        let password = Credential::Password(SecretText::new("secret".to_owned()));
        let shared = mail_auth::Entry::new(&account(), mail_auth::Slot::ContactsPassword);
        secrets.set(&shared, &password).await.unwrap();
        let sources = ["https://one.example.test/", "https://two.example.test/"].map(|url| {
            new_source(
                new_id(),
                SourceKind::Server {
                    url: url.to_owned(),
                    account: Some(account()),
                    login: Some("ada".to_owned()),
                },
            )
        });
        for source in &sources {
            let keys = server_keys(&source.id, Some(&account())).unwrap();
            assert_eq!(keys, vec![secret_key(&source.id).unwrap(), shared.clone()]);
            secrets.set(&keys[0], &password).await.unwrap();
            let mut write = store.write().await.unwrap();
            contact::put_source(&mut write, source).await.unwrap();
            write.commit().await.unwrap();
        }
        let [one, two] = sources;
        let has = async |key: mail_auth::Entry| secrets.get(&key).await.is_ok();

        let target = Target::Source(one.id.clone());
        remove(&store, &secrets, &target, OnRemove::Keep)
            .await
            .unwrap();
        assert!(!has(secret_key(&one.id).unwrap()).await);
        assert!(has(secret_key(&two.id).unwrap()).await);
        assert!(has(shared.clone()).await);

        let target = Target::Source(two.id.clone());
        remove(&store, &secrets, &target, OnRemove::Keep)
            .await
            .unwrap();
        assert!(!has(secret_key(&two.id).unwrap()).await);
        assert!(!has(shared.clone()).await);
    }

    fn account() -> AccountId {
        mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(0xa1))
    }
}
