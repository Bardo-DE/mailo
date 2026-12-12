//! Folders: listing them, and creating, renaming, deleting and following them.
//!
//! The same calls serve the command line and the window. [`change`] decides with
//! [`mail_domain::folder::plan`], writes the local half at once and queues the server's half in
//! the outbox, so a folder made on a train is there immediately and on the server after the
//! next sync — or put back, if the server refuses it for good.

use crate::account::AccountError;
use mail_domain::folder::Refusal;
use crate::error::CoreError;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::folder::{FolderContents, FolderCtx, plan};
use mail_domain::{Applied, Folder, FolderWork, Incoming, LabelOrigin, MailboxRef};
use mail_logic::accounts::Accounts;
use mail_store::{Reads, Store, StoreError, folder, label, remote};

/// Make a folder change: here at once, on the server when the outbox next drains.
///
/// Returns what was applied, so a caller can say what happened and, like any other op, undo it
/// with `inverse`. A refusal changes nothing, and neither does a change that cannot be queued:
/// a folder that exists only here is a folder the server will contradict at the next listing, so
/// the change and its queued work are one transaction.
pub async fn change(
    store: &Store,
    accounts: &Accounts,
    account: AccountId,
    work: FolderWork,
    now: Timestamp,
) -> Result<Applied, Refusal> {
    let configured = crate::sync::connected_one(accounts, &account).ok_or(Refusal::NoAccount)?;
    let failed = |e: StoreError| Refusal::Store(e.to_string());
    let mut write = store.write().await.map_err(failed)?;
    let folders = folder::list(&mut write, &account)
        .await
        .map_err(failed)?
        .into_iter()
        .map(|stored| stored.folder)
        .collect::<Vec<_>>();
    let labels = label::list(&mut write, &account).await.map_err(failed)?;
    let contents = match &work {
        // Only a delete reads it, and only a delete needs the cost of asking.
        FolderWork::Delete { path, .. } => {
            contents(
                &mut write,
                &MailboxRef {
                    account: account.clone(),
                    path: path.clone(),
                },
            )
            .await
            .map_err(failed)?
        }
        _ => FolderContents::default(),
    };
    let applied = plan(
        &work,
        &FolderCtx {
            account: account.clone(),
            incoming: &configured.plan.incoming,
            caps: &configured.caps,
            folders: &folders,
            labels: &labels,
            contents: &contents,
        },
    )?;
    crate::write::apply(&mut write, &account, &applied.forward, now)
        .await
        .map_err(failed)?;
    if let Some(intent) = applied.remote.clone() {
        crate::write::enqueue(&mut write, &account, intent, &applied.inverse, None, now)
            .await
            .map_err(failed)?;
    }
    write.commit().await.map_err(failed)?;
    Ok(applied)
}

/// What the store holds in `mailbox`: the messages addressed there, and those carrying the
/// provider's label of the same name.
async fn contents(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
) -> Result<FolderContents, StoreError> {
    let mapped = remote::messages_in(reads, mailbox).await?;
    let labelled = match label::by_name(reads, &mailbox.account, &mailbox.path).await? {
        Some(named) if named.origin == LabelOrigin::Provider => {
            label::messages(reads, named.id).await?
        }
        _ => Vec::new(),
    };
    Ok(FolderContents { mapped, labelled })
}

/// What one account's folder listing has to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listing {
    /// A POP3 account has the one mailbox, and no folders.
    Pop3,
    /// A local account is kept on this computer: labels only, no server folders.
    Local,
    /// A server account whose folders have not been listed yet.
    Unlisted,
    /// The folders the server listed.
    Folders(Vec<Folder>),
}

/// One account and its [`Listing`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountFolders {
    pub address: String,
    pub listing: Listing,
}

/// Every folder, per account; `account` narrows it to one.
pub async fn list(
    reads: &mut impl Reads,
    accounts: &Accounts,
    account: Option<AccountId>,
) -> Result<Vec<AccountFolders>, CoreError> {
    let accounts = crate::sync::connected(accounts);
    if accounts.is_empty() {
        return Err(CoreError::from(AccountError::NoAccounts));
    }
    let wanted: Vec<_> = accounts
        .iter()
        .filter(|c| account.as_ref().is_none_or(|a| *a == c.id))
        .collect();
    let listed = crate::read::each(wanted, async |configured| {
        let listing = match configured.plan.incoming {
            Incoming::Pop3 { .. } => Listing::Pop3,
            Incoming::Local => Listing::Local,
            Incoming::Imap(_) | Incoming::Graph | Incoming::Jmap { .. } => {
                let folders = folder::list(reads, &configured.id).await?;
                if folders.is_empty() {
                    Listing::Unlisted
                } else {
                    Listing::Folders(folders.into_iter().map(|stored| stored.folder).collect())
                }
            }
        };
        Ok::<_, CoreError>(AccountFolders {
            address: configured.address.clone(),
            listing,
        })
    })
    .await;
    listed.into_iter().collect()
}
