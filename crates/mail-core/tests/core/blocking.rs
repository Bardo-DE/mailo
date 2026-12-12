//! The async entry points, called with the accounts read from the store.
//!
//! Each of these tests is a `#[tokio::test]` that stands a server up on a thread of its own and
//! awaits the answer here; the library is async and starts no runtime, so the runtime is the
//! test's own, the one the store was opened on.

use mail_core::CoreError;
use mail_core::Store;
use mail_core::secrets::ClientRegistry;
use mail_core::sync::{self, live, report::Hooks, report::PassEnd};
use mail_domain::AccountId;
use mail_domain::MessageId;
use std::sync::Arc;

pub async fn run_with(
    store: Arc<Store>,
    secrets: mail_core::secrets::Vault,
    registry: &ClientRegistry,
    now: jiff::Timestamp,
    hooks: Hooks,
) -> Result<Vec<PassEnd>, CoreError> {
    let accounts = crate::support::accounts(&store).await;
    sync::run_with(store, secrets, registry, &accounts, now, hooks).await
}

pub async fn folder_now_with(
    store: Arc<Store>,
    secrets: mail_core::secrets::Vault,
    registry: &ClientRegistry,
    account: AccountId,
    path: &str,
    now: jiff::Timestamp,
) -> Result<PassEnd, CoreError> {
    let accounts = crate::support::accounts(&store).await;
    let mailbox = mail_domain::MailboxRef {
        account,
        path: path.to_owned(),
    };
    sync::folder_now_with(
        store,
        secrets,
        registry,
        &accounts,
        &mailbox,
        now,
        Default::default(),
    )
    .await
}

pub async fn fetch_part_with(
    store: &Arc<Store>,
    secrets: mail_core::secrets::Vault,
    registry: &ClientRegistry,
    message: MessageId,
    section: &mail_domain::Section,
    now: jiff::Timestamp,
) -> Result<(), CoreError> {
    let accounts = crate::support::accounts(store).await;
    sync::fetch_part_with(store, secrets, registry, &accounts, message, section, now).await
}

pub async fn fetch_body_with(
    store: Arc<Store>,
    secrets: mail_core::secrets::Vault,
    registry: &ClientRegistry,
    message: MessageId,
    now: jiff::Timestamp,
) -> Result<(), (mail_domain::Retry, String)> {
    let accounts = crate::support::accounts(&store).await;
    sync::fetch_body_with(store, secrets, registry, &accounts, message, now).await
}

pub async fn listen_with(
    store: Arc<Store>,
    secrets: mail_core::secrets::Vault,
    registry: &ClientRegistry,
    account: AccountId,
    watch: live::Watch,
    heard: &(dyn Fn(live::Heard) + Sync),
) -> Result<(), mail_logic::schedule::Lost> {
    let accounts = crate::support::accounts(&store).await;
    live::listen_with(store, secrets, registry, &accounts, account, watch, heard).await
}
