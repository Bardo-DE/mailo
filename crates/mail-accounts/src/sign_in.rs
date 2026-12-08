//! Why a sign-in with one of the accounts service's issuers ended without an account, and which
//! issuers sign in from the browser alone. Doing the sign-in is `mail_core::account`'s.

use crate::issuer_from_service;
use account_provider::Issuer;

/// Why a direct sign-in ended without an account. Each says itself in plain words
/// (`Display`); what to offer next is the front end's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignInError {
    /// This installation has no OAuth client for the issuer, so its page cannot be opened.
    #[error("Mail has no sign-in set up for {}.", named(.0))]
    NoClient(Issuer),
    /// The issuer hosts no mail Mail reads, or the account does not sign in with it.
    #[error("Mail can't sign in to this account with {}.", named(.0))]
    NotMail(Issuer),
    /// The person closed or denied the sign-in on the issuer's page.
    #[error("Sign-in cancelled")]
    Declined,
    /// The sign-in was cancelled here, before the browser came back.
    #[error("Sign-in cancelled")]
    Cancelled,
    /// No browser came back in time.
    #[error("The sign-in took too long. Try again when you're ready.")]
    TimedOut,
    /// The person signed in again as someone other than the account that asked.
    #[error("You signed in as {signed}, not {asked}.")]
    OtherAccount { asked: String, signed: String },
    /// No browser would open the page.
    #[error("Couldn't open your browser: {0}")]
    Browser(String),
    /// The issuer could not be reached, or answered with something that was not a sign-in.
    #[error("Couldn't finish signing in: {0}")]
    Network(String),
    /// The account or its sign-in could not be kept.
    #[error("Couldn't save the account: {0}")]
    Store(String),
}

/// An issuer as the person knows it.
pub fn name_of(issuer: Issuer) -> &'static str {
    match issuer {
        Issuer::Google => "Google",
        Issuer::Microsoft => "Microsoft",
        Issuer::Fastmail => "Fastmail",
        Issuer::Dropbox => "Dropbox",
        Issuer::Box => "Box",
        _ => "this provider",
    }
}

/// [`name_of`], for the words of an error, which hold the issuer by reference.
fn named(issuer: &Issuer) -> &'static str {
    name_of(*issuer)
}

/// Whether accounts of `issuer` are mail Mail can add from a sign-in alone: the issuer names its
/// servers (`mail_domain::presets::preset_for_issuer`), so nothing is left to ask once the browser is done.
pub fn signs_in_directly(issuer: Issuer) -> bool {
    issuer_from_service(issuer).is_ok()
}
