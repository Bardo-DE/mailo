//! Opening the Add Account window, as the parts that offer it see it: what it opens with
//! ([`Ask`]), the context that answers ([`AddAccountWindows`]) and the one the program
//! records for the launched window ([`record_opener`]), so a part asks and does not name the
//! window. And signing in straight in the browser ([`direct`]), which Settings, the Space's menu
//! and the dialog all offer.

pub mod direct;

use crate::space::Handle;
use crate::spaces::Asker;
use dioxus::prelude::*;
use mail_domain::AccountId;
use mail_domain::providers::ProviderId;
use std::sync::{Arc, OnceLock};

/// What the window opens with: the address of an account being signed in again, already typed,
/// the provider picked for a new one, whose form it opens at, and the Space that asked for it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ask {
    pub address: Option<String>,
    pub provider: Option<ProviderId>,
    /// Whom an account added is given to; nobody when it was asked for from outside the Spaces, or
    /// is only signed in again.
    pub asker: Option<Asker>,
}

/// Whatever opens the add-account window: the UI kit's event loop in the launched window, a recorder
/// in a test.
pub trait OpenAddAccount: Send + Sync + 'static {
    /// Open the window for `ask`, or raise it when it is open.
    fn open(&self, ask: Ask);
}

/// Where "Add account…" goes, as a root context. Without one it is the UI kit's `open_window_with`.
#[derive(Clone)]
pub struct AddAccountWindows(pub Arc<dyn OpenAddAccount>);

impl std::fmt::Debug for AddAccountWindows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AddAccountWindows")
    }
}

/// Open the add-account window, or raise it, for the Space on screen in this window. Call it from
/// an event handler.
pub fn open_here() {
    request(Ask {
        asker: try_consume_context::<Handle>().map(|spaces| spaces.asker()),
        ..Ask::default()
    });
}

/// Open the window with `address` already typed: signing an account in again. Call it from an
/// event handler.
pub fn open_for(address: String) {
    request(Ask {
        address: Some(address),
        provider: None,
        asker: None,
    });
}

/// What a failure that asks to allow Mail again opens: Add Account, the one way an account comes
/// back. Call it from an event handler.
pub fn allow_again() {
    request(Ask::default());
}

fn request(ask: Ask) {
    match try_consume_context::<AddAccountWindows>() {
        Some(windows) => windows.0.open(ask),
        None => match OPENER.get() {
            Some(open) => open(ask),
            None => log::warn!("nothing opens the Add Account window here"),
        },
    }
}

static OPENER: OnceLock<fn(Ask)> = OnceLock::new();

/// Record how the launched program opens the window, for an ask no context answers. The first
/// call wins.
pub fn record_opener(open: fn(Ask)) {
    #[expect(clippy::let_underscore_must_use, reason = "the first call wins")]
    let _ = OPENER.set(open);
}

/// The account mailo's client has for `address`, which the add has just written.
pub async fn account_at(address: &str) -> Option<AccountId> {
    let client = crate::live::client();
    crate::data::account_rows(&client)
        .await
        .into_iter()
        .find(|row| row.address == address)
        .map(|row| row.id)
}
