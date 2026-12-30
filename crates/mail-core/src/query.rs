//! The store's half of the search language: the names a typed `label:` and `account:` stand for.
//!
//! Reading a typed line into a [`Filter`](mail_domain::Filter) needs no store and is
//! `mail_logic::query`; the names it resolves against are asked of the store here, and handed to
//! its `Known`.

/// A label the person names, on one account.
pub use mail_store::label::create as create_label;
/// The saved views: every one, one kept, one forgotten.
pub use mail_store::view::{list as views, put as put_view, remove as remove_view};

use crate::error::Logged;
use mail_domain::AccountId;
use mail_domain::LabelId;
use mail_store::{Reads, account, label};

/// Every label name in the store, with the label that bears it.
///
/// The other half of `label:`, kept next to the parser it feeds rather than at each surface,
/// because that is where the two drifted: `mailo search` passed a resolver and the window passed
/// `parse`, whose resolver knows no names. `label:travel` therefore worked in the terminal and,
/// in the window, became a full-text search for the literal string — no results and no error.
///
/// A name can appear more than once: `UNIQUE (account, name)` is per account, so the same word
/// on two accounts is two labels, and someone typing it means both.
pub async fn known_labels(reads: &mut impl Reads) -> Vec<(String, LabelId)> {
    let accounts: Vec<AccountId> = account::list(reads)
        .await
        .or_log_default("the accounts could not be read for their labels")
        .into_iter()
        .map(|account| account.id)
        .collect();
    labels_of(reads, &accounts).await
}

/// [`known_labels`], of `accounts` alone.
pub async fn labels_of(reads: &mut impl Reads, accounts: &[AccountId]) -> Vec<(String, LabelId)> {
    let mut labels = Vec::new();
    for account in accounts {
        labels.extend(
            label::list(reads, account)
                .await
                .or_log_default("an account's labels could not be read"),
        );
    }
    labels.into_iter().map(|l| (l.name, l.id)).collect()
}

/// Every account in the store, by its address: the other half of `account:`.
pub async fn known_accounts(reads: &mut impl Reads) -> Vec<(String, AccountId)> {
    account::list(reads)
        .await
        .or_log_default("the accounts could not be read for their addresses")
        .into_iter()
        .map(|account| (account.plan.address, account.id))
        .collect()
}

#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
