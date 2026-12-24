//! What goes wrong keeping or minting a credential.

use crate::net::NetError;
use crate::secrets::{LoopbackError, VaultError};
use mail_domain::{Retry, Retryable};
use std::path::PathBuf;
use std::time::Duration;

/// How an exchange with an issuer's token endpoint failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExchangeFault {
    /// The issuer said no: the grant or the sign-in is not good.
    #[error("the issuer refused it")]
    Refused,
    /// The endpoint did not answer.
    #[error("token endpoint unreachable")]
    Unreachable,
    /// The endpoint answered with something that is not a token response.
    #[error("the token endpoint answered unreadably")]
    Unreadable,
}

/// The credential an account keeps is not what an operation needs. Signing in again replaces it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UnusableCredential {
    /// Graph is the account's route, and nothing Graph can use is stored for it.
    #[error("no Microsoft Graph sign-in is stored for {address}")]
    NoGraphSignIn { address: String },
    /// Sending through Graph needs a token, and the account keeps a password.
    #[error("sending through Graph needs a Microsoft sign-in, not a password")]
    GraphNeedsToken,
    /// An account that reads through Graph signs in with Microsoft, and this one does not.
    #[error("an account that reads through Microsoft Graph signs in with Microsoft")]
    GraphNeedsMicrosoft,
    /// No OAuth client is configured for Microsoft, so there is no way to sign in to Graph.
    #[error("no OAuth client id is configured, so Microsoft Graph cannot be signed in to")]
    NoOAuthClient,
    /// What is kept for Graph is not a token.
    #[error("the Microsoft Graph credential kept for this account is not a token")]
    GraphNotAToken,
    /// What is kept is an API key or a key pair, which is never kept as a sign-in.
    #[error("the credential kept for this account is not a password or token")]
    NotAPasswordOrToken,
    /// The keyring's entry for a key or certificate holds another kind of secret.
    #[error("the keyring entry for {kind} {fingerprint} holds something else")]
    HoldsSomethingElse { kind: KeyKind, fingerprint: String },
}

/// What a keyring entry was meant to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyKind {
    #[error("S/MIME certificate")]
    Smime,
    #[error("OpenPGP key")]
    OpenPgp,
}

/// A credential could not be read, kept, renewed or minted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CredentialError {
    /// The vault said no. What it asks of the person is [`SecretTrouble::of`]'s to say.
    #[error("secret store: {0}")]
    Vault(#[from] VaultError),
    /// An exchange with the issuer's token endpoint failed: `what` was being asked, and `said` is
    /// the issuer's own description when it gave one.
    #[error("{what}: {fault}{}", .said.as_ref().map(|said| format!(": {said}")).unwrap_or_default())]
    Exchange {
        what: &'static str,
        fault: ExchangeFault,
        said: Option<String>,
    },
    /// The issuer sent the browser back with an error: what it said.
    #[error("authorization declined: {0}")]
    Declined(String),
    /// The browser came back with something that was not this sign-in's answer, or not at all.
    #[error("the sign-in did not complete: {0}")]
    Unfinished(LoopbackError),
    /// The issuer gave an access token and no refresh token, so the account would stop working
    /// when the access token expired.
    #[error("issuer returned no refresh token; access_type=offline may have been ignored")]
    NoRefreshToken,
    /// A renewal answered with no token.
    #[error("the issuer answered a refresh with no token")]
    NoTokenIssued,
    /// What the account kept is not a browser sign-in, and the caller needs one.
    #[error("only a browser sign-in names its account")]
    NotABrowserSignIn,
    /// A Microsoft sign-in was needed to send through Graph, and the account's is another kind.
    #[error("sending through Graph needs a Microsoft sign-in")]
    NotAMicrosoftSignIn,
    /// The issuer's answer to who signed in named no address.
    #[error("reading who signed in: the issuer named no address")]
    NoAddress,
    /// A server refused the account's sign-in after it was renewed, and says so as it was heard.
    #[error("{said}: sign in to {address} again")]
    SignInRefused { address: String, said: String },
    /// A registry file of OAuth clients that is there and cannot be read.
    #[error("{}: unreadable: {source}", .path.display())]
    Unreadable {
        path: PathBuf,
        #[source]
        source: crate::net::Source,
    },
    /// The registry of OAuth clients could not be written as JSON.
    #[error("cannot encode the registry: {0}")]
    Encode(#[source] serde_json::Error),
    /// A file the credentials' configuration lives in could not be read or written.
    #[error("{}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The issuer could not be reached, or the connection to it failed.
    #[error(transparent)]
    Net(#[from] NetError),
}

impl Retryable for CredentialError {
    fn retry(&self) -> Retry {
        match self {
            // Missing is a sign-in to ask for; a locked keyring is a wait (`SecretTrouble`).
            CredentialError::Vault(_) => SecretTrouble::of(self).retry(),
            // An issuer that cannot be reached this minute has refused nothing.
            CredentialError::Exchange {
                fault: ExchangeFault::Unreachable | ExchangeFault::Unreadable,
                ..
            }
            | CredentialError::Io { .. } => Retry::After(Duration::from_secs(5)),
            CredentialError::Net(error) => error.retry(),
            // The issuer's or the sign-in's no, or what was kept is not what the caller needs:
            // the person signs in again.
            _ => SecretTrouble::of(self).retry(),
        }
    }
}

/// What a failure to read an account's secret asks of the person. Decided here and nowhere else:
/// every caller that reads a credential, and [`CredentialError`]'s own retry, asks this.
///
/// Only a credential that is not there is a sign-in to ask for. A keyring that is locked or does
/// not answer holds a credential that may be perfectly good, and asking the person to sign in
/// again because of it sends them to fix the wrong thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretTrouble {
    /// No credential to use: nothing is kept under the name, or what is kept does not decode
    /// (signing in again replaces it). Also every failure that is not the vault's own.
    Absent,
    /// The keyring did not answer, in plain words. The read is tried again later; signing in
    /// again would not help.
    Unreachable(&'static str),
}

/// How long a locked or absent keyring is left before the read is tried again: long enough not
/// to nag a person who is about to unlock it, short enough that mail resumes soon after they do.
const KEYRING_WAIT: Duration = Duration::from_secs(60);

impl SecretTrouble {
    /// What `error`, from reading a secret, asks of the person.
    pub fn of(error: &CredentialError) -> Self {
        match error {
            CredentialError::Vault(error) => Self::of_vault(error),
            _ => SecretTrouble::Absent,
        }
    }

    /// What `error`, the vault's, asks of the person.
    pub fn of_vault(error: &VaultError) -> Self {
        match error {
            VaultError::NotFound | VaultError::Unreadable(_) => SecretTrouble::Absent,
            VaultError::Locked => SecretTrouble::Unreachable("the keyring is locked"),
            VaultError::Unavailable(_) => {
                SecretTrouble::Unreachable("the keyring is not reachable")
            }
        }
    }

    /// What is done about it: sign in again, or wait for the keyring.
    pub fn retry(&self) -> Retry {
        match self {
            SecretTrouble::Absent => Retry::NeedsReauth,
            SecretTrouble::Unreachable(_) => Retry::After(KEYRING_WAIT),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_credential_is_a_sign_in_and_a_locked_keyring_is_a_wait() {
        let missing = CredentialError::from(VaultError::NotFound);
        assert_eq!(SecretTrouble::of(&missing), SecretTrouble::Absent);
        assert_eq!(SecretTrouble::of(&missing).retry(), Retry::NeedsReauth);
        // An item that does not decode is replaced by signing in again.
        assert_eq!(
            SecretTrouble::of_vault(&VaultError::Unreadable(None)),
            SecretTrouble::Absent
        );
        let locked = CredentialError::from(VaultError::Locked);
        assert_eq!(
            SecretTrouble::of(&locked),
            SecretTrouble::Unreachable("the keyring is locked")
        );
        let unavailable = CredentialError::from(VaultError::Unavailable(None));
        assert_eq!(
            SecretTrouble::of(&unavailable),
            SecretTrouble::Unreachable("the keyring is not reachable")
        );
        // The error's own retry asks the same question, so the outbox waits too.
        for error in [locked, unavailable] {
            assert_eq!(error.retry(), Retry::After(KEYRING_WAIT), "{error:?}");
            assert!(!error.retry().needs_person());
        }
        assert_eq!(missing.retry(), Retry::NeedsReauth);
    }

    /// Every fault the vault knows is classed on purpose: only a missing or unreadable secret asks
    /// for a sign-in.
    #[test]
    fn each_vault_error_is_classed_and_none_but_missing_ones_prompt() {
        for (fault, absent) in [
            (VaultError::NotFound, true),
            (VaultError::Unreadable(None), true),
            (VaultError::Locked, false),
            (VaultError::Unavailable(None), false),
        ] {
            let shown = format!("{fault:?}");
            assert_eq!(
                SecretTrouble::of_vault(&fault) == SecretTrouble::Absent,
                absent,
                "{shown}"
            );
        }
    }
}
