use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::Syncing;
use mail_domain::AccountId;
use mail_domain::*;

/// How many rows the list pane asks for at a time.
pub const PAGE: u32 = 100;

/// The account's name as the window writes it: the description the person gave it, else its
/// address, or "Local folders".
pub fn named(account: &mail_core::client::query::Account) -> String {
    if let Some(description) = &account.description {
        description.clone()
    } else if account.local {
        LOCAL_FOLDERS.to_owned()
    } else {
        account.address.clone()
    }
}

/// One account as the sidebar draws it: the id, the address, and the plan the provider comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRow {
    pub id: AccountId,
    pub address: String,
    pub plan: AccountPlan,
    /// What the person calls it, written in place of the address where the window names it.
    pub description: Option<String>,
    /// Whether the person paused its syncing.
    pub syncing: Syncing,
}

/// Every account the store can read, oldest first; one it cannot is left out ([`mail_core::Store`]
/// logs it).
pub async fn account_rows(client: &Client) -> Vec<AccountRow> {
    // An unreadable list of accounts is an empty one, as the doc says.
    let accounts = client.stored().list_accounts().await.unwrap_or_default();
    let mut rows = Vec::with_capacity(accounts.len());
    for account in accounts {
        // An account whose preferences cannot be read is shown as one with none kept: by its
        // address, syncing.
        let (description, syncing) = match client.stored().account_prefs(account.id.clone()).await {
            Ok(prefs) => (prefs.description, prefs.syncing),
            Err(_) => (None, Syncing::default()),
        };
        rows.push(AccountRow {
            id: account.id,
            address: account.plan.address.clone(),
            plan: account.plan,
            description,
            syncing,
        });
    }
    rows
}

/// Every account as a row, from the accounts the client keeps read ([`mail_core::client::query::Accounts`],
/// which carries each one's preferences): a component draws from it without asking the store, and
/// draws again when an account, its folders or its preferences change. Empty until the client's
/// first read, which is also what a read that failed shows.
pub fn use_account_rows() -> Memo<Vec<AccountRow>> {
    let every = crate::live::use_live(|| mail_core::client::query::Accounts);
    use_memo(move || {
        every
            .read()
            .value()
            .map(|accounts| rows_of(accounts))
            .unwrap_or_default()
    })
}

/// [`account_rows`], from the accounts the client keeps read: no store is asked.
pub fn rows_of(accounts: &[mail_core::client::query::Account]) -> Vec<AccountRow> {
    accounts
        .iter()
        .map(|account| AccountRow {
            id: account.id.clone(),
            address: account.address.clone(),
            plan: account.plan.clone(),
            description: account.description.clone(),
            syncing: if account.paused {
                Syncing::Paused
            } else {
                Syncing::default()
            },
        })
        .collect()
}

impl AccountRow {
    /// Whether this is local folders: mail kept on this computer, never synced, never sent from.
    /// The same test as [`mail_core::client::sync::local_accounts`].
    pub fn is_local(&self) -> bool {
        !self.plan.incoming.caps().has_server
    }

    /// The account's name as the window writes it: the description the person gave it, else
    /// its address, or "Local folders".
    pub fn shown(&self) -> String {
        if let Some(description) = &self.description {
            description.clone()
        } else if self.is_local() {
            LOCAL_FOLDERS.to_owned()
        } else {
            self.address.clone()
        }
    }
}

/// Whether nothing the list shows has a server, so there is nothing for a sync to do: every
/// account in the Space's `scope` is local folders, or there is no account at all. The sidebar then has no sync mark and
/// the list's ⋯ no Sync Now.
pub fn syncs_nothing(rows: &[AccountRow], scope: &crate::space::Scope) -> bool {
    rows.iter()
        .filter(|row| scope.shows(row.id.clone()))
        .all(|row| row.is_local())
}

/// What the window calls the local-only account, wherever it names it.
pub const LOCAL_FOLDERS: &str = "Local folders";

/// Every configured account, or why the client could not say. Where an empty answer would be
/// acted on (taking accounts out of the Spaces), a failed read must not look like no accounts.
#[cfg(any(test, feature = "testing"))]
pub async fn known_accounts(
    client: &Client,
) -> Result<Vec<AccountId>, mail_core::client::CallError> {
    Ok(client
        .stored()
        .list_accounts()
        .await?
        .into_iter()
        .map(|account| account.id)
        .collect())
}

/// Every configured account, for the places that are not scoped to one.
pub async fn accounts(client: &Client) -> Vec<AccountId> {
    account_rows(client)
        .await
        .into_iter()
        .map(|row| row.id)
        .collect()
}

/// Every account there is, in order, and how the window names it.
pub fn account_names(rows: &[AccountRow]) -> Vec<(AccountId, String)> {
    rows.iter()
        .map(|row| (row.id.clone(), row.shown()))
        .collect()
}
