//! What is kept, read where the caller is: the store's own answers, for a caller that has no store.
//!
//! A small read the caller needs at once (the draft it is about to open, the key it is about to
//! show) and the few plain writes it makes by hand. Each is a snapshot or a write of its own,
//! committed when the call returns. What is drawn and must keep up with the store is a query
//! ([`crate::client::Query`]) instead, read in the client's tasks and read again as it moves.

use crate::client::{CallError, Client};
use crate::read::AccountPrefs;
use email_crypto::{openpgp, smime};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    Draft, DraftId, Filter, Folder, Label, Message, MessageId, Page, Patch, PgpKey,
    Placed, Query, Rule, SmimeCert, Thread, ThreadId, ThreadSummary, Vacation,
};
use mail_store::account::{StoredAccount, Syncing};
use mail_store::contact::{Card, CardId, Contact, Group, GroupId, Origin};
use mail_store::message::{Offline, Sender};
use mail_store::thread::{Place, Scope};
use mail_store::{Read, Store, StoreError, Write};

/// The store's answers, through a client ([`Client::stored`]).
///
/// Every call is `async`: it waits for a reader or the writer, behind whatever an ingest or a
/// long query holds. So none is made from a frame being drawn; what a frame shows is a query
/// ([`crate::client::Query`]) and what a press changes is an act ([`crate::client::Act`]).
#[derive(Clone, Copy, Debug)]
pub struct Stored<'a>(&'a Client);

impl Client {
    /// What is kept, read and written in transactions of their own ([`Stored`]).
    pub fn stored(&self) -> Stored<'_> {
        Stored(self)
    }

    /// What a search reads ([`crate::search::run`]): the store, which it opens snapshots of.
    pub fn source(&self) -> &Store {
        self.store()
    }
}

/// `found`, or the [`StoreError::NotFound`] that says there is no such `what`.
fn required<T>(found: Option<T>, what: &'static str) -> Result<T, StoreError> {
    found.ok_or(StoreError::NotFound { what })
}

impl Stored<'_> {
    /// Read in a snapshot of its own.
    async fn read<T>(
        &self,
        read: impl AsyncFnOnce(&mut Read) -> Result<T, StoreError>,
    ) -> Result<T, CallError> {
        let mut snapshot = self.0.store().read().await?;
        Ok(read(&mut snapshot).await?)
    }

    /// Write in a transaction of its own, committed when `write` succeeds.
    async fn write<T>(
        &self,
        write: impl AsyncFnOnce(&mut Write) -> Result<T, StoreError>,
    ) -> Result<T, CallError> {
        let mut transaction = self.0.store().write().await?;
        let done = write(&mut transaction).await?;
        transaction.commit().await?;
        Ok(done)
    }

    /// The bytes of the blob `hash`, if the store holds it.
    pub async fn blob(&self, hash: mail_domain::BlobHash) -> Result<Option<Vec<u8>>, CallError> {
        self.read(async |read| mail_store::blob::get(read, &hash).await)
            .await
    }

    /// Keep `bytes` as a blob, and the hash that names them.
    pub async fn put_blob(&self, bytes: &[u8]) -> Result<mail_domain::BlobHash, CallError> {
        self.write(async |write| mail_store::blob::put(write, bytes).await)
            .await
    }

    /// The blob holding attachment `index` of `message` decoded, made from the message's own
    /// bytes when it is not kept apart (`crate::attach::blob_of`). May decode a whole
    /// message, so it is called where a read is, not where a frame is drawn.
    pub async fn attachment_blob(
        &self,
        message: &Message,
        index: usize,
    ) -> Result<mail_domain::BlobHash, CallError> {
        let mut transaction = self.0.store().write().await?;
        let blob = crate::attach::blob_of(&mut transaction, message, index).await?;
        transaction.commit().await?;
        Ok(blob)
    }

    pub async fn identity(
        &self,
        id: mail_domain::IdentityId,
    ) -> Result<Option<mail_domain::Identity>, CallError> {
        self.read(async |read| mail_store::account::identity(read, id).await)
            .await
    }

    pub async fn account_prefs(&self, account: AccountId) -> Result<AccountPrefs, CallError> {
        self.read(async |read| crate::read::account_prefs(read, &account).await)
            .await
    }

    pub async fn signature(
        &self,
        id: mail_domain::SignatureId,
    ) -> Result<mail_domain::Signature, CallError> {
        self.read(async |read| {
            required(mail_store::account::signature(read, id).await?, "signature")
        })
        .await
    }

    /// The mailboxes a background watch follows, on every account ([`mail_logic::accounts::followed`]).
    pub async fn followed_folders(&self) -> Result<Vec<mail_domain::MailboxRef>, CallError> {
        self.read(async |read| {
            let accounts = mail_store::account::list(read).await?;
            let folders = crate::read::each(accounts, async |account| {
                mail_store::folder::list(read, &account.id).await
            })
            .await;
            let folders = folders
                .into_iter()
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .map(|stored| stored.folder)
                .collect::<Vec<_>>();
            Ok(mail_logic::accounts::followed(&folders))
        })
        .await
    }

    pub async fn card(&self, id: &CardId) -> Result<Option<Card>, CallError> {
        self.read(async |read| mail_store::contact::card(read, id).await)
            .await
    }

    pub async fn card_of(&self, address: &str) -> Result<Option<Card>, CallError> {
        self.read(async |read| mail_store::contact::card_of(read, address).await)
            .await
    }

    pub async fn account(&self, id: AccountId) -> Result<Option<StoredAccount>, CallError> {
        self.read(async |read| mail_store::account::get(read, &id).await)
            .await
    }

    pub async fn list_accounts(&self) -> Result<Vec<StoredAccount>, CallError> {
        self.read(async |read| mail_store::account::list(read).await)
            .await
    }

    pub async fn sender_history(&self) -> Result<Vec<Sender>, CallError> {
        self.read(async |read| mail_store::message::senders(read).await)
            .await
    }

    /// What the account's server was last seen to support ([`crate::act::caps_here`]).
    pub async fn caps(
        &self,
        account: AccountId,
        now: Timestamp,
    ) -> Result<mail_domain::AccountCaps, CallError> {
        self.read(async |read| Ok(crate::act::caps_here(read, &account, now).await))
            .await
    }

    pub async fn folders(&self, account: AccountId) -> Result<Vec<Folder>, CallError> {
        self.read(async |read| {
            Ok(mail_store::folder::list(read, &account)
                .await?
                .into_iter()
                .map(|stored| stored.folder)
                .collect())
        })
        .await
    }

    /// Write the caller's own changes, atomically, at `now`.
    pub async fn apply(
        &self,
        account: AccountId,
        patch: &Patch,
        now: Timestamp,
    ) -> Result<(), CallError> {
        self.write(async |write| crate::write::apply(write, &account, patch, now).await)
            .await
    }

    pub async fn put_vacation(
        &self,
        account: AccountId,
        vacation: Option<&Vacation>,
        now: Timestamp,
    ) -> Result<(), CallError> {
        self.write(async |write| {
            mail_store::rule::put_vacation(write, &account, vacation, now).await
        })
        .await
    }

    pub async fn thread(&self, id: ThreadId) -> Result<Thread, CallError> {
        self.read(async |read| {
            required(crate::read::thread(read, id).await?, "thread")
        })
        .await
    }

    pub async fn threads(
        &self,
        query: &Query,
        now: Timestamp,
    ) -> Result<Page<ThreadSummary>, CallError> {
        self.read(async |read| crate::read::threads(read, query, now).await)
            .await
    }

    pub async fn count(&self, filter: &Filter, now: Timestamp) -> Result<u64, CallError> {
        let everywhere = Scope {
            account: None,
            place: Place::Everywhere,
        };
        self.read(async |read| mail_store::filter::count(read, filter, &everywhere, now).await)
            .await
    }

    pub async fn message(&self, id: MessageId) -> Result<Message, CallError> {
        self.read(async |read| required(crate::read::message(read, id).await?, "message"))
            .await
    }

    pub async fn placed(&self, message: MessageId) -> Result<Vec<Placed>, CallError> {
        self.read(async |read| crate::read::placed(read, message).await)
            .await
    }

    pub async fn draft(&self, id: DraftId) -> Result<Draft, CallError> {
        self.read(async |read| required(crate::read::draft(read, id).await?, "draft"))
            .await
    }

    pub async fn drafts(&self, account: AccountId) -> Result<Vec<Draft>, CallError> {
        self.read(async |read| crate::read::drafts(read, &account).await)
            .await
    }

    pub async fn offline(&self, account: AccountId) -> Result<Offline, CallError> {
        self.read(async |read| mail_store::message::offline(read, &account).await)
            .await
    }

    pub async fn set_account_description(
        &self,
        account: AccountId,
        description: Option<&str>,
    ) -> Result<(), CallError> {
        self.write(async |write| {
            mail_store::account::set_description(write, &account, description).await
        })
        .await
    }

    pub async fn set_account_syncing(
        &self,
        account: AccountId,
        syncing: Syncing,
    ) -> Result<(), CallError> {
        self.write(async |write| mail_store::account::set_syncing(write, &account, syncing).await)
            .await
    }

    /// Keep `account`'s labels on its server as keywords, or here alone.
    pub async fn set_account_keeps_labels(
        &self,
        account: AccountId,
        keeps: bool,
    ) -> Result<(), CallError> {
        self.write(async |write| {
            mail_store::account::set_keep_labels(write, &account, keeps).await
        })
        .await
    }

    pub async fn set_folder_role(
        &self,
        account: AccountId,
        role: mail_domain::MailboxRole,
        path: Option<&str>,
    ) -> Result<(), CallError> {
        self.write(async |write| mail_store::folder::pick_role(write, &account, role, path).await)
            .await
    }

    pub async fn vacation(&self, account: AccountId) -> Result<Option<Vacation>, CallError> {
        self.read(async |read| mail_store::rule::vacation(read, &account).await)
            .await
    }

    pub async fn rules(&self, account: AccountId) -> Result<Vec<Rule>, CallError> {
        self.read(async |read| mail_store::rule::list(read, &account).await)
            .await
    }

    pub async fn labels(&self, account: AccountId) -> Result<Vec<Label>, CallError> {
        self.read(async |read| mail_store::label::list(read, &account).await)
            .await
    }

    pub async fn contact(&self, address: &str) -> Result<Option<Contact>, CallError> {
        self.read(async |read| mail_store::contact::get(read, address).await)
            .await
    }

    pub async fn contacts_matching(
        &self,
        typed: &str,
        k: usize,
    ) -> Result<Vec<Contact>, CallError> {
        self.read(async |read| mail_store::contact::suggest(read, typed, k).await)
            .await
    }

    pub async fn put_contact(
        &self,
        address: &str,
        name: Option<&str>,
        origin: &Origin,
    ) -> Result<Contact, CallError> {
        self.write(async |write| mail_store::contact::put(write, address, name, origin).await)
            .await
    }

    pub async fn group(&self, id: &GroupId) -> Result<Option<Group>, CallError> {
        self.read(async |read| mail_store::contact::group(read, id).await)
            .await
    }

    pub async fn pgp_keys(&self) -> Result<Vec<PgpKey>, CallError> {
        self.read(async |read| mail_store::key::pgp::list(read).await)
            .await
    }

    pub async fn pgp_key(
        &self,
        fingerprint: openpgp::Fingerprint,
    ) -> Result<Option<PgpKey>, CallError> {
        self.read(async |read| mail_store::key::pgp::get(read, fingerprint).await)
            .await
    }

    pub async fn smime_certs(&self) -> Result<Vec<SmimeCert>, CallError> {
        self.read(async |read| mail_store::key::smime::list(read).await)
            .await
    }

    pub async fn smime_cert(
        &self,
        fingerprint: smime::Fingerprint,
    ) -> Result<Option<SmimeCert>, CallError> {
        self.read(async |read| mail_store::key::smime::get(read, fingerprint).await)
            .await
    }
}
