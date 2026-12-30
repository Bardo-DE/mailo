//! Why a sync could not be done, and why an account's pass could not run.

use crate::runtime::RuntimeError;
use mail_auth::CredentialError;
use mail_domain::{AuthPlan, OAuthIssuer, Retry};
use mail_store::StoreError;
use std::sync::Arc;

/// A sync, or a check of an account's server, could not be done as asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SyncError {
    /// An account's stored plan would not read back.
    #[error("{address}: stored plan is unreadable: {source}")]
    PlanUnreadable {
        address: String,
        #[source]
        source: StoreError,
    },
    /// An account's stored capabilities would not read back.
    #[error("{address}: stored capabilities are unreadable: {source}")]
    CapsUnreadable {
        address: String,
        #[source]
        source: StoreError,
    },
    #[error("{address}: no capabilities recorded. Something has gone wrong with setup.")]
    NoCaps { address: String },
    /// The incoming server was reached and would not take the sign-in, in its own words.
    /// `login_has_domain` says the login has an `@` in it, which some servers do not want.
    #[error("{host} did not accept the sign-in as {login}: {said}{}", at_sign_hint(.login_has_domain))]
    SignInRefused {
        host: String,
        login: String,
        said: String,
        login_has_domain: bool,
    },
    /// The server mail is sent through was reached and would not take the sign-in, in its own
    /// words, where the incoming one took it.
    #[error("The server for sending refused the sign-in as {login} ({host}): {said}")]
    SendingRefused {
        host: String,
        login: String,
        said: String,
    },
    /// The incoming server could not be reached to try the sign-in: nothing answered, or it would
    /// not finish the handshake. Not a refusal, so the person is not told the password was wrong.
    #[error("{host} could not be reached: {source}")]
    ServerUnreachable {
        host: String,
        #[source]
        source: RuntimeError,
    },
    /// A pass could not run, and what to do about it.
    #[error("{error}")]
    Pass { retry: Retry, error: Arc<PassError> },
}

/// What is added to a refused sign-in whose login has an `@` in it.
fn at_sign_hint(login_has_domain: &bool) -> &'static str {
    if *login_has_domain {
        " Some servers want the user name without the part after the @."
    } else {
        ""
    }
}

/// Why an account's pass could not run. What a person is told is the `Display`; what the caller
/// acts on is the [`Retry`] kept beside it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PassError {
    /// The wire, the protocol or an engine failed; `prefix` says what was being done, ending in
    /// the words that join it to the failure.
    #[error("{prefix}{source}")]
    Runtime {
        prefix: &'static str,
        #[source]
        source: RuntimeError,
    },
    #[error("{prefix}{source}")]
    Credential {
        prefix: &'static str,
        #[source]
        source: CredentialError,
    },
    #[error("{prefix}{source}")]
    Store {
        prefix: &'static str,
        #[source]
        source: StoreError,
    },
    /// The sign-in has expired and this installation has no client id for its issuer.
    #[error("{}", crate::account::no_client_id(.issuer))]
    NoClientId { issuer: OAuthIssuer },
    /// The account has no credential stored.
    #[error("{}", crate::account::no_credential(.auth))]
    NoCredential { auth: AuthPlan },
    /// The keyring did not answer, in plain words.
    #[error("{why}")]
    KeyringUnreachable { why: &'static str },
    #[error("no OAuth client id is configured, so nothing can be sent")]
    NoClientIdToSend,
    #[error("POP3 needs a password credential")]
    Pop3NeedsPassword,
    /// The account's protocol cannot do `what`.
    #[error("{address} is {protocol}, which cannot {what}")]
    Unsupported {
        address: String,
        protocol: &'static str,
        what: &'static str,
    },
}
