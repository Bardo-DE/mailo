//! The logic of mailo: everything that is neither the window nor the terminal.
//!
//! Sync and the fetch state machines, accounts and the lookup of their servers, composing, the store
//! behind rules and search, contacts, the switches kept in the config directory, and the rest, over the pure crates
//! (`mail-domain`, `mail_domain::mime`, `mail-proto`, `mail_domain::pim`, `mail-logic`) and the I/O ones (`mail-store`,
//! `mail-net`, `mail-auth`, `mail-backends`, and [`runtime`], which carries between them). `mail-app` is its only user, and draws two front-ends over it: the window
//! (`mail_ui::ui`) and the command line (`mail_app::cli`).
//!
//! The way in is [`Mail`]: one handle over the store, the secrets, the environment and the clock,
//! with the operations that wait on a network as `async` methods grouped by what they are for.
//! This crate starts no runtime and reads no environment variable; the front-end owns both and
//! hands them in.
//!
//! This crate never depends on a toolkit that draws (`dioxus`, `ds`,
//! `ui-blitz`): `scripts/check-boundary.sh` fails the build if it does. A function here returns
//! a value for a front-end to word, not the words of one.

pub mod account;
pub mod act;
pub mod agent;
pub mod arrival;
pub mod attach;
pub mod attachment_image;
pub mod attachment_words;
pub mod auth;
pub mod bimi;
pub mod client;
pub mod compose;
pub mod config;
pub mod contacts;
pub mod discover;
pub mod environment;
pub mod erase;
pub mod error;
pub mod export;
pub(crate) mod file;
pub mod folder;
pub mod follow_up;
pub mod formats;
pub mod gather;
pub mod history;
pub mod html_document;
pub mod identity;
pub mod import;
pub mod invite;
pub mod junk;
pub mod label;
pub mod list_mail;
pub(crate) mod lock;
pub mod mail;
pub mod message;
pub mod not_sent;
pub mod notify;
pub mod offline;
pub mod pgp;
pub mod phishing;
pub mod profile;
pub mod protect;
pub mod provider;
pub mod query;
pub mod read;
pub mod receipt;
pub mod reread;
pub mod rules;
pub mod runtime;
pub mod schedule;
pub mod search;
pub mod server_search;
pub mod signature;
pub mod single;
pub mod smime;
pub mod snooze;
pub mod sync;
pub mod template;
pub mod transfer;
pub mod unsubscribe;
pub mod upkeep;
pub mod vip;
pub mod write;

/// What the window tells the body pass it is reading and fetching, so the pass does not repeat it.
pub use crate::runtime::wanted;
/// The runtime types mail-core's API hands out and takes: re-exported, so a front end goes
/// through mail-core alone.
pub use crate::runtime::{
    Arrival, Came, Destination, Logged, Searched, ServerHits, absorb, absorb_into, assemble, fetch,
    sieve::Pushed,
};
pub use environment::{Environment, Program};
pub use error::CoreError;
pub use mail::{AccountOps, Clock, ContactOps, CryptoOps, Mail, OAuthClients, RuleOps, SyncOps};
pub use mail_auth::{ClientRegistry, Vault};
/// The store a front end opens and hands to mail-core, what its commits say changed, and what
/// its calls fail with.
pub use mail_store::{Areas, Generation, Store, StoreError, Topics, Touched};

/// What a front end's integration tests arrange the world with beyond the credentials' doubles:
/// rows seeded into a store without writing SQL, the runtime's pieces read back, and an engine.
#[cfg(feature = "testing")]
pub mod fixtures {
    pub use crate::runtime::ImapEngine;
    pub use crate::runtime::assemble::absorb_rebuilt_into;
    pub use crate::runtime::bimi;
    pub use crate::runtime::pgp::secret_key;
    pub use mail_store::testing as seed;
    pub use mail_store::{in_read, in_write};

    /// Keeps `password` in `vault` as the one `account` signs in to receive with, as adding the
    /// account does.
    pub async fn keep_password(
        vault: &mail_auth::Vault,
        account: &mail_domain::AccountId,
        password: &str,
    ) -> Result<(), mail_auth::VaultError> {
        let entry = mail_auth::Entry::new(account, mail_auth::Slot::IncomingPassword);
        let secret = mail_auth::SecretText::new(password.to_owned());
        vault
            .set(&entry, &mail_auth::Credential::Password(secret))
            .await
    }
}

#[cfg(test)]
mod password_tests;
#[cfg(test)]
mod support_tests;
