//! The async entry points, waited on from a plain test thread.
//!
//! Most of these tests stand a server up on a thread of their own and read the answer in a
//! `#[test]`; the library is async and starts no runtime, so each call here is awaited on a
//! runtime made for it, as the application's edge does with its own. A test that is `async`
//! itself calls the library directly instead.

use account_core::AccountId;
use mail_core::CoreError;
use mail_core::sync::{self, live, report::Hooks, report::PassEnd};
use mail_domain::MessageId;
use mail_secrets::{AccountSecrets, ClientRegistry};
use mail_store::SqliteStore;
use std::future::Future;
use std::sync::Arc;

/// Wait for `work` on a current-thread runtime of its own.
pub fn block_on<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the test")
        .block_on(work)
}

pub fn run_with(
    store: Arc<SqliteStore>,
    secrets: Arc<dyn AccountSecrets>,
    registry: &ClientRegistry,
    now: chrono::DateTime<chrono::Utc>,
    hooks: Hooks<'_>,
) -> Result<Vec<PassEnd>, CoreError> {
    let accounts = crate::support::accounts(&store);
    block_on(sync::run_with(
        store, secrets, registry, &accounts, now, hooks,
    ))
}

pub fn folder_now_with(
    store: Arc<SqliteStore>,
    secrets: Arc<dyn AccountSecrets>,
    registry: &ClientRegistry,
    account: AccountId,
    path: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<PassEnd, CoreError> {
    let accounts = crate::support::accounts(&store);
    let mailbox = mail_domain::MailboxRef {
        account,
        path: path.to_owned(),
    };
    block_on(sync::folder_now_with(
        store,
        secrets,
        registry,
        &accounts,
        &mailbox,
        now,
        Default::default(),
    ))
}

pub fn fetch_part_with(
    store: &Arc<SqliteStore>,
    secrets: Arc<dyn AccountSecrets>,
    registry: &ClientRegistry,
    message: MessageId,
    section: &mail_domain::Section,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), CoreError> {
    let accounts = crate::support::accounts(store);
    block_on(sync::fetch_part_with(
        store, secrets, registry, &accounts, message, section, now,
    ))
}

pub fn fetch_body_with(
    store: Arc<SqliteStore>,
    secrets: Arc<dyn AccountSecrets>,
    registry: &ClientRegistry,
    message: MessageId,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), (mail_domain::Retry, String)> {
    let accounts = crate::support::accounts(&store);
    block_on(sync::fetch_body_with(
        store, secrets, registry, &accounts, message, now,
    ))
}

pub fn listen_with(
    store: Arc<SqliteStore>,
    secrets: Arc<dyn AccountSecrets>,
    registry: &ClientRegistry,
    account: AccountId,
    watch: live::Watch,
    heard: &dyn Fn(live::Heard),
) -> Result<(), live::Lost> {
    let accounts = crate::support::accounts(&store);
    block_on(live::listen_with(
        store, secrets, registry, &accounts, account, watch, heard,
    ))
}
