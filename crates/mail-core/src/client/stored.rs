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
    Draft, DraftId, Filter, Folder, Hue, Label, LabelId, Message, MessageId, Page, PgpKey, Placed,
    Query, Rule, SmimeCert, Thread, ThreadId, ThreadSummary, Vacation,
};
use mail_logic::rules::server::{Owed, ServerCopy};
use mail_store::account::{StoredAccount, Syncing};
use mail_store::contact::{Card, CardId, Contact, Group, GroupId, Origin};
use mail_store::message::{Offline, Sender};
use mail_store::thread::{Place, Scope};
use mail_store::{Store, StoreError};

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
    /// The bytes of the blob `hash`, if the store holds it.
    pub async fn blob(&self, hash: mail_domain::BlobHash) -> Result<Option<Vec<u8>>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::blob::get(&mut read, &hash).await?)
            })
            .await
    }

    /// Keep `bytes` as a blob, and the hash that names them.
    pub async fn put_blob(&self, bytes: &[u8]) -> Result<mail_domain::BlobHash, CallError> {
        let bytes = bytes.to_vec();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = mail_store::blob::put(&mut write, &bytes).await?;
                write.commit().await?;
                Ok(done)
            })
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
        let message = message.clone();
        self.0
            .on_runtime(async move |client| {
                let mut transaction = client.store().write().await?;
                let blob = crate::attach::blob_of(&mut transaction, &message, index).await?;
                transaction.commit().await?;
                Ok(blob)
            })
            .await
    }

    /// The bytes of attachment `index` of `message` decoded ([`Stored::attachment_blob`]), or the
    /// error that says they are not kept.
    pub async fn attachment(&self, message: &Message, index: usize) -> Result<Vec<u8>, CallError> {
        let blob = self.attachment_blob(message, index).await?;
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::read::blob(&mut read, &blob).await?)
            })
            .await
    }

    pub async fn identity(
        &self,
        id: mail_domain::IdentityId,
    ) -> Result<Option<mail_domain::Identity>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::account::identity(&mut read, id).await?)
            })
            .await
    }

    pub async fn account_prefs(&self, account: AccountId) -> Result<AccountPrefs, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::read::account_prefs(&mut read, &account).await?)
            })
            .await
    }

    pub async fn signature(
        &self,
        id: mail_domain::SignatureId,
    ) -> Result<mail_domain::Signature, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(required(
                    mail_store::account::signature(&mut read, id).await?,
                    "signature",
                )?)
            })
            .await
    }

    pub async fn card(&self, id: &CardId) -> Result<Option<Card>, CallError> {
        let id = id.clone();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::contact::card(&mut read, &id).await?)
            })
            .await
    }

    pub async fn card_of(&self, address: &str) -> Result<Option<Card>, CallError> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::contact::card_of(&mut read, &address).await?)
            })
            .await
    }

    pub async fn account(&self, id: AccountId) -> Result<Option<StoredAccount>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::account::get(&mut read, &id).await?)
            })
            .await
    }

    pub async fn list_accounts(&self) -> Result<Vec<StoredAccount>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::account::list(&mut read).await?)
            })
            .await
    }

    pub async fn sender_history(&self) -> Result<Vec<Sender>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::message::senders(&mut read).await?)
            })
            .await
    }

    /// What the account's server was last seen to support ([`crate::act::caps_here`]).
    pub async fn caps(
        &self,
        account: AccountId,
        now: Timestamp,
    ) -> Result<mail_domain::AccountCaps, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::act::caps_here(&mut read, &account, now).await?)
            })
            .await
    }

    pub async fn folders(&self, account: AccountId) -> Result<Vec<Folder>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::folder::list(&mut read, &account)
                    .await?
                    .into_iter()
                    .map(|stored| stored.folder)
                    .collect())
            })
            .await
    }

    /// Give a label a colour, or let the window choose again with `None`.
    pub async fn set_label_colour(
        &self,
        label: LabelId,
        hue: Option<Hue>,
    ) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                mail_store::label::set_hue(&mut write, label, hue).await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    pub async fn put_vacation(
        &self,
        account: AccountId,
        vacation: Option<&Vacation>,
        now: Timestamp,
    ) -> Result<(), CallError> {
        let vacation = vacation.cloned();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                mail_store::rule::put_vacation(&mut write, &account, vacation.as_ref(), now)
                    .await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    pub async fn thread(&self, id: ThreadId) -> Result<Thread, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(required(
                    crate::read::thread(&mut read, id).await?,
                    "thread",
                )?)
            })
            .await
    }

    /// A page of the conversations `query` lists, of the accounts in `scope`.
    pub async fn threads(
        &self,
        scope: &mail_logic::scope::Scope,
        query: &Query,
        now: Timestamp,
    ) -> Result<Page<ThreadSummary>, CallError> {
        let query = Query {
            filter: scope.over(query.filter.clone()),
            ..query.clone()
        };
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::read::threads(&mut read, &query, now).await?)
            })
            .await
    }

    /// How many conversations `filter` matches, of the accounts in `scope`.
    pub async fn count(
        &self,
        scope: &mail_logic::scope::Scope,
        filter: &Filter,
        now: Timestamp,
    ) -> Result<u64, CallError> {
        let filter = scope.over(filter.clone());
        self.0
            .on_runtime(async move |client| {
                let everywhere = Scope {
                    account: None,
                    place: Place::Everywhere,
                };
                let mut read = client.store().read().await?;
                Ok(mail_store::filter::count(&mut read, &filter, &everywhere, now).await?)
            })
            .await
    }

    /// The launcher's unread count ([`crate::client::query::unread`]).
    pub async fn unread(
        &self,
        scope: &mail_logic::scope::Scope,
        places: mail_logic::notify::Places,
        now: Timestamp,
    ) -> Result<u64, CallError> {
        let scope = scope.clone();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::client::query::unread(&mut read, &scope, places, now).await?)
            })
            .await
    }

    pub async fn message(&self, id: MessageId) -> Result<Message, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(required(
                    crate::read::message(&mut read, id).await?,
                    "message",
                )?)
            })
            .await
    }

    pub async fn placed(&self, message: MessageId) -> Result<Vec<Placed>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::read::placed(&mut read, message).await?)
            })
            .await
    }

    pub async fn draft(&self, id: DraftId) -> Result<Draft, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(required(crate::read::draft(&mut read, id).await?, "draft")?)
            })
            .await
    }

    /// The draft that took the place of `old`, which is gone, when a fetch put one there.
    pub async fn successor(&self, old: DraftId) -> Result<Option<DraftId>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                let mut at = old;
                // Each replacement is a new draft, so the chain ends.
                while let Some(next) = mail_store::draft::successor(&mut read, at).await? {
                    if crate::read::draft(&mut read, next).await?.is_some() {
                        return Ok(Some(next));
                    }
                    at = next;
                }
                Ok(None)
            })
            .await
    }

    pub async fn drafts(&self, account: AccountId) -> Result<Vec<Draft>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::read::drafts(&mut read, &account).await?)
            })
            .await
    }

    pub async fn offline(&self, account: AccountId) -> Result<Offline, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::message::offline(&mut read, &account).await?)
            })
            .await
    }

    /// How many drafts of `account` have not been sent ([`crate::read::unsent`]).
    pub async fn unsent(&self, account: AccountId) -> Result<usize, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::read::unsent(&mut read, &account).await?)
            })
            .await
    }

    pub async fn set_account_description(
        &self,
        account: AccountId,
        description: Option<&str>,
    ) -> Result<(), CallError> {
        let description = description.map(str::to_owned);
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                mail_store::account::set_description(&mut write, &account, description.as_deref())
                    .await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    pub async fn set_account_syncing(
        &self,
        account: AccountId,
        syncing: Syncing,
    ) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                mail_store::account::set_syncing(&mut write, &account, syncing).await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    /// Keep `account`'s labels on its server as keywords, or here alone.
    pub async fn set_account_keeps_labels(
        &self,
        account: AccountId,
        keeps: bool,
    ) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                mail_store::account::set_keep_labels(&mut write, &account, keeps).await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    pub async fn set_folder_role(
        &self,
        account: AccountId,
        role: mail_domain::MailboxRole,
        path: Option<&str>,
    ) -> Result<(), CallError> {
        let path = path.map(str::to_owned);
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                crate::folder::pick_role(&mut write, &account, role, path.as_deref()).await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    pub async fn vacation(&self, account: AccountId) -> Result<Option<Vacation>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::rule::vacation(&mut read, &account).await?)
            })
            .await
    }

    /// What the account's server is owed of `copy`, and why it has not taken it; `None` when it
    /// holds what is kept here, or keeps none.
    pub async fn server_owed(
        &self,
        account: AccountId,
        copy: ServerCopy,
    ) -> Result<Option<Owed>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                let Some(stored) = mail_store::account::get(&mut read, &account).await? else {
                    return Ok(None);
                };
                Ok(crate::rules::server::owed_to(&mut read, &account, &stored.plan, copy).await?)
            })
            .await
    }

    pub async fn rules(&self, account: AccountId) -> Result<Vec<Rule>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::rule::list(&mut read, &account).await?)
            })
            .await
    }

    pub async fn labels(&self, account: AccountId) -> Result<Vec<Label>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::label::list(&mut read, &account).await?)
            })
            .await
    }

    pub async fn contact(&self, address: &str) -> Result<Option<Contact>, CallError> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::contact::get(&mut read, &address).await?)
            })
            .await
    }

    pub async fn contacts_matching(
        &self,
        typed: &str,
        k: usize,
    ) -> Result<Vec<Contact>, CallError> {
        let typed = typed.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::contact::suggest(&mut read, &typed, k).await?)
            })
            .await
    }

    pub async fn put_contact(
        &self,
        address: &str,
        name: Option<&str>,
        origin: &Origin,
    ) -> Result<Contact, CallError> {
        let (address, name, origin) = (address.to_owned(), name.map(str::to_owned), origin.clone());
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = mail_store::contact::put(&mut write, &address, name.as_deref(), &origin)
                    .await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    pub async fn group(&self, id: &GroupId) -> Result<Option<Group>, CallError> {
        let id = id.clone();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::contact::group(&mut read, &id).await?)
            })
            .await
    }

    pub async fn pgp_keys(&self) -> Result<Vec<PgpKey>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::key::pgp::list(&mut read).await?)
            })
            .await
    }

    pub async fn pgp_key(
        &self,
        fingerprint: openpgp::Fingerprint,
    ) -> Result<Option<PgpKey>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::key::pgp::get(&mut read, fingerprint).await?)
            })
            .await
    }

    pub async fn smime_certs(&self) -> Result<Vec<SmimeCert>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::key::smime::list(&mut read).await?)
            })
            .await
    }

    pub async fn smime_cert(
        &self,
        fingerprint: smime::Fingerprint,
    ) -> Result<Option<SmimeCert>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(mail_store::key::smime::get(&mut read, fingerprint).await?)
            })
            .await
    }
}
