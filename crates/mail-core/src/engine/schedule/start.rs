//! Where each account's link begins, and how the set of links follows the set of accounts.

use crate::runtime::Logged;
use crate::runtime::fetch::{Link, Live};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{Filter, JMAP_ALL, MailboxRef};
use mail_store::thread::{Place, Scope};
use mail_store::{Store, account, sync};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// When the last pass of `account` finished, as the store recorded it: the pass's own record
/// ([`account::passes`]), or where there is none yet the newest mailbox stamp, which is all a
/// store from before that record has. The stamp moves as a pass ingests, so it says progress
/// rather than a pass that ran to its end, and is only the fallback.
pub async fn last_synced(store: &Store, account: &AccountId) -> Option<Timestamp> {
    let finished = passes_of(store, account)
        .await
        .or_log("how the account's last pass ended could not be read")
        .flatten()
        .and_then(|passes| passes.finished);
    match finished {
        Some(finished) => Some(finished),
        None => stamp_of(store, account)
            .await
            .or_log("when the account last synced could not be read")
            .flatten(),
    }
}

async fn passes_of(
    store: &Store,
    account: &AccountId,
) -> Result<Option<account::Passes>, mail_store::StoreError> {
    let mut read = store.read().await?;
    account::passes(&mut read, account).await
}

async fn stamp_of(
    store: &Store,
    account: &AccountId,
) -> Result<Option<Timestamp>, mail_store::StoreError> {
    let mut read = store.read().await?;
    sync::last_synced(&mut read, account).await
}

/// Whether the store holds anything of `account`'s: a cursor, or mail that an import left
/// without one.
async fn has_mail(store: &Store, account: &AccountId, now: Timestamp) -> bool {
    holds_mail(store, account, now)
        .await
        .or_log("the account's mail could not be read")
        .unwrap_or(false)
}

async fn holds_mail(
    store: &Store,
    account: &AccountId,
    now: Timestamp,
) -> Result<bool, mail_store::StoreError> {
    let mut read = store.read().await?;
    for path in ["INBOX", JMAP_ALL] {
        let mailbox = MailboxRef {
            account: account.clone(),
            path: path.to_owned(),
        };
        if sync::cursor(&mut read, &mailbox).await?.is_some() {
            return Ok(true);
        }
    }
    let scope = Scope {
        account: Some(account.clone()),
        place: Place::Everywhere,
    };
    Ok(mail_store::filter::count(&mut read, &Filter::All, &scope, now).await? > 0)
}

/// The link an account begins at: knowing nothing, or resting after an earlier window's pass.
///
/// `last` is when the store says that pass finished, if it does. Without a time the account is
/// said to be current as of `now`, so that it is not shown as stale for a reason nobody can
/// give. Either way it polls again at once: a window opening on mail that is minutes old is
/// what the old loop answered with a pass a beat after the first paint.
pub fn link_for(last: Option<Timestamp>, mail: bool, now: Timestamp) -> Link {
    match (last, mail) {
        (None, false) => Link::Fresh,
        (last, _) => Link::Current {
            at: last.unwrap_or(now).min(now),
            trouble: Vec::new(),
            live: Live::Polling,
        },
    }
}

/// [`link_for`], asking the store.
pub async fn probe(store: &Store, account: &AccountId, now: Timestamp) -> Link {
    link_for(
        last_synced(store, account).await,
        has_mail(store, account, now).await,
        now,
    )
}

/// Every account that has a server, with the link it begins at.
pub async fn initial(
    store: &Store,
    accounts: &[(AccountId, Duration)],
    now: Timestamp,
) -> BTreeMap<AccountId, Link> {
    futures_util::future::join_all(
        accounts
            .iter()
            .map(async |(id, _)| (id.clone(), probe(store, id, now).await)),
    )
    .await
    .into_iter()
    .collect()
}

/// What changed between the accounts that have links and the accounts that exist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// Accounts to give a link.
    pub added: Vec<AccountId>,
    /// Accounts whose link goes, with any pass it is running.
    pub removed: Vec<AccountId>,
}

/// The links to add and drop so that `known` matches `wanted`.
pub fn reconcile(known: &BTreeSet<AccountId>, wanted: &[(AccountId, Duration)]) -> Changes {
    let wanted_ids: BTreeSet<AccountId> = wanted.iter().map(|(id, _)| id.clone()).collect();
    Changes {
        added: wanted_ids.difference(known).cloned().collect(),
        removed: known.difference(&wanted_ids).cloned().collect(),
    }
}
