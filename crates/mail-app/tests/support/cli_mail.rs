//! A [`Mail`] around a test's store, for driving `cli::run`.
//!
//! The handle is the program's own (`edge::mail`) with what a test must not leave to the machine
//! changed: the clock stands still at `now`, no secret reaches the machine's keyring, and the OAuth
//! clients are named here rather than left to whatever the edge was given.
//!
//! None, on purpose: these tests drive `account add` for Google and Microsoft addresses and read
//! the advice an OAuth account gets with no client at hand. A client (even
//! `mail_core::client::testing::fake_clients`) would start a sign-in instead, and wait on a browser.

use jiff::Timestamp;
use mail_core::{ClientRegistry, Clock, Mail, Store, Vault};
use std::sync::Arc;

/// The command `args` types, as `main` reads it, or what it is told is wrong.
pub fn parse(args: &[String]) -> Result<mail_app::cli::Command, String> {
    mail_app::cli::read(args)
        .map(|cli| cli.command.expect("a command was typed"))
        .map_err(|e| e.to_string())
}

/// The handle over `store`, at `now`, with no OAuth client at hand.
pub fn mail_at(store: &Arc<Store>, now: Timestamp) -> Mail {
    mail_os::process::mail(store, None)
        .with_clients(ClientRegistry::default())
        .with_vault(Vault::in_memory())
        .with_clock(Clock::following(move || now))
}

/// The plan of the account stored at `address`, if one is.
pub async fn plan_of(store: &Arc<Store>, address: &str) -> Option<mail_domain::AccountPlan> {
    let roster = mail_os::process::mail(store, None).roster().await.unwrap();
    roster
        .by_address(address)
        .map(|account| account.plan.clone())
}

/// A client over `store`, for reading back what a command wrote through the calls a window
/// makes. Made inside the test's runtime.
pub fn client(store: &Arc<Store>) -> mail_core::client::Client {
    mail_core::client::Client::open(
        store.clone(),
        mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
    )
}
