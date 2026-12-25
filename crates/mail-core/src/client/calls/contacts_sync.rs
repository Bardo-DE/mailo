//! What the client says and does about keeping contacts in step with servers
//! (`crate::contacts::sources` and `consent`).

use crate::client::net::Browse;
use crate::client::pure::contacts::{Ask, ConsentError, Failure, OnRemove, Target};
use crate::client::{CallError, Client};
use crate::fetch::{Event, Trigger};
use jiff::Timestamp;
use mail_auth::SecretText;
use mail_domain::{AccountId, AuthPlan};
use mail_store::contact::{self, Source, SourceKind};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// What the client says and does about contact sync.
#[derive(Clone, Copy, Debug)]
pub struct ContactSync<'a>(pub(super) &'a Client);

impl Client {
    /// Contact sync, over this client's store and the servers it reaches.
    pub fn contact_sync(&self) -> ContactSync<'_> {
        ContactSync(self)
    }
}

/// How one source has been going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub source: String,
    /// When it last went through.
    pub done_at: Option<Timestamp>,
    /// Why the last try did not.
    pub failure: Option<Failure>,
}

impl From<&Source> for Run {
    fn from(source: &Source) -> Self {
        Run {
            source: source.id.clone(),
            done_at: source.done_at,
            failure: source.failure.as_ref().map(|(failure, _)| *failure),
        }
    }
}

/// An account whose provider has contacts to sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedAccount {
    pub id: AccountId,
    pub address: String,
    /// The provider's name, where its contacts are changed.
    pub provider: String,
    pub on: bool,
    /// `None` while it was never turned on.
    pub run: Option<Run>,
}

/// An address book that is not an account's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptBook {
    pub target: Target,
    pub name: String,
    pub url: String,
    /// `None` for a book nothing keeps in step any more.
    pub run: Option<Run>,
}

/// Everything contact sync has to show.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncState {
    pub accounts: Vec<SyncedAccount>,
    pub books: Vec<KeptBook>,
}

impl ContactSync<'_> {
    pub async fn state(&self) -> Result<SyncState, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                let roster = mail.roster().await?;
                let mut read = client.store().read().await?;
                let sources = contact::sources(&mut read).await?;
                let kept = contact::books(&mut read).await?;
                let accounts = crate::sync::connected(&roster)
                    .into_iter()
                    .filter_map(|account| {
                        let AuthPlan::OAuth { issuer, .. } = &account.plan.auth else {
                            return None;
                        };
                        let provider = mail.providers().by_issuer(issuer)?;
                        provider.contacts.as_ref()?;
                        let source = sources.iter().find(|source| {
                            matches!(&source.kind, SourceKind::Account(id) if *id == account.id)
                        });
                        Some(SyncedAccount {
                            id: account.id,
                            address: account.address,
                            provider: provider.name.clone(),
                            on: source.is_some_and(|source| source.enabled),
                            run: source.map(Run::from),
                        })
                    })
                    .collect();
                let servers = sources.iter().filter_map(|source| {
                    let SourceKind::Server { url, .. } = &source.kind else {
                        return None;
                    };
                    let names: Vec<&str> = kept
                        .iter()
                        .filter(|book| book.source.as_ref() == Some(&source.id))
                        .filter_map(|book| book.name.as_deref())
                        .collect();
                    Some(KeptBook {
                        target: Target::Source(source.id.clone()),
                        name: match names.is_empty() {
                            true => url.clone(),
                            false => names.join(", "),
                        },
                        url: url.clone(),
                        run: Some(Run::from(source)),
                    })
                });
                let left = kept
                    .iter()
                    .filter(|book| book.source.is_none())
                    .map(|book| KeptBook {
                        target: Target::Book(book.url.clone()),
                        name: book.name.clone().unwrap_or_else(|| book.url.clone()),
                        url: book.url.clone(),
                        run: None,
                    });
                let books = servers.chain(left).collect();
                Ok(SyncState { accounts, books })
            })
            .await
    }

    /// `ContactOps::turn_on`, and a pass of the account asked for, which its contacts follow.
    /// Dropping the future ends a sign-in waiting in the browser.
    pub async fn turn_on(
        &self,
        account: AccountId,
        ask: Ask,
        browse: Arc<Browse>,
        wait: Duration,
    ) -> Result<(), ConsentError> {
        let gone = CancellationToken::new();
        let cancelled = gone.clone();
        let _ends_with_this_future = gone.drop_guard();
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                let contacts = mail.contacts();
                tokio::select! {
                    turned = contacts.turn_on(&account, ask, &*browse, wait) => turned?,
                    // Nobody is left to read this: the future that asked is gone.
                    () = cancelled.cancelled() => return Err(ConsentError::Declined),
                }
                client.tell(account, Event::Start(Trigger::Manual));
                Ok(())
            })
            .await
    }

    pub async fn turn_off(&self, account: AccountId) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                Ok(client.shared_mail().contacts().turn_off(&account).await?)
            })
            .await
    }

    /// Sync the source `id` now. A failure is kept on the source too.
    pub async fn sync_now(&self, id: String) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                client.shared_mail().contacts().sync_source(&id).await?;
                Ok(())
            })
            .await
    }

    /// `ContactOps::add_server`.
    pub async fn add_book(
        &self,
        url: String,
        user: String,
        password: SecretText,
    ) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                Ok(mail.contacts().add_server(&url, &user, password).await?)
            })
            .await
    }

    /// `ContactOps::remove_book`.
    pub async fn remove_book(&self, target: Target, contacts: OnRemove) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                let mail = client.shared_mail();
                Ok(mail.contacts().remove_book(&target, contacts).await?)
            })
            .await
    }
}
