//! Every integration test of `mail_app::cli`, in one binary: the command line driven as `main` drives it,
//! over a store in a scratch directory. The window's tests are `mail-app`'s.
//!
//! A file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo nextest run -p mail-app --test cli -E 'test(cli::)'`.

// The helpers the tests share, declared once.
#[path = "../support/cli_mail.rs"]
mod cli_mail;
#[path = "../support/sealed.rs"]
mod sealed;
use email_crypto::testing::smime as smime_support;

/// The one set of bounds the tests read keys, certificates and messages under.
fn limits() -> email_crypto::Limits {
    email_crypto::Limits::default()
}

// The account the window's tests use too (`mail-app/tests/support/store.rs`).
#[path = "../support/account.rs"]
mod store;

mod cli;
mod cli_watch_notify_offline;
mod everyday;
mod folders;
mod import_export;
mod invites;
mod pgp;
mod phishing;
mod printing;
mod receipts;
mod rules;
mod send_later;
mod smime;
mod unsubscribe;
