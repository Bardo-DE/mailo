//! The async entry points, called on a [`Mail`] made of what a test varies.
//!
//! Each of these tests is a `#[tokio::test]` that stands a server up on a thread of its own and
//! awaits the answer here; the library is async and starts no runtime, so the runtime is the
//! test's own, the one the store was opened on.

use mail_auth::ClientRegistry;
use mail_core::mail::Clock;
use mail_core::sync::{live, report::Hooks, report::PassEnd};
use mail_core::{CoreError, Mail, Store};
use mail_domain::AccountId;
use mail_domain::MessageId;
use std::sync::Arc;

/// A handle over `store` with these secrets and OAuth clients, at `now`.
pub fn mail(
    store: &Arc<Store>,
    secrets: mail_auth::Vault,
    registry: &ClientRegistry,
    now: jiff::Timestamp,
) -> Mail {
    Mail::new(store.clone(), tokio::runtime::Handle::current())
        .with_vault(secrets)
        .with_clients(registry.clone())
        .with_clock(Clock::following(move || now))
}

pub async fn run(
    store: Arc<Store>,
    secrets: mail_auth::Vault,
    registry: &ClientRegistry,
    now: jiff::Timestamp,
    hooks: Hooks,
) -> Result<Vec<PassEnd>, CoreError> {
    mail(&store, secrets, registry, now).sync().run(hooks).await
}

pub async fn folder_now(
    store: Arc<Store>,
    secrets: mail_auth::Vault,
    registry: &ClientRegistry,
    account: AccountId,
    path: &str,
    now: jiff::Timestamp,
) -> Result<PassEnd, CoreError> {
    mail(&store, secrets, registry, now)
        .sync()
        .folder_now(account, path, Default::default())
        .await
}

pub async fn fetch_part(
    store: &Arc<Store>,
    secrets: mail_auth::Vault,
    registry: &ClientRegistry,
    message: MessageId,
    section: &mail_domain::Section,
    now: jiff::Timestamp,
) -> Result<(), CoreError> {
    mail(store, secrets, registry, now)
        .sync()
        .fetch_part(message, section)
        .await
}

pub async fn fetch_body(
    store: Arc<Store>,
    secrets: mail_auth::Vault,
    registry: &ClientRegistry,
    message: MessageId,
    now: jiff::Timestamp,
) -> Result<(), (mail_domain::Retry, String)> {
    mail(&store, secrets, registry, now)
        .sync()
        .fetch_body(message)
        .await
}

pub async fn listen(
    store: Arc<Store>,
    secrets: mail_auth::Vault,
    registry: &ClientRegistry,
    account: AccountId,
    watch: live::Watch,
    heard: &(dyn Fn(live::Heard) + Sync),
) -> Result<(), mail_logic::schedule::Lost> {
    let live::Watch {
        cancel,
        hold,
        grace,
        clock,
    } = watch;
    Mail::new(store, tokio::runtime::Handle::current())
        .with_vault(secrets)
        .with_clients(registry.clone())
        .with_clock(clock)
        .sync()
        .listen(account, cancel, hold, grace, heard)
        .await
}
