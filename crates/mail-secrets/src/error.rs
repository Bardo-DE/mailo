//! What goes wrong keeping or minting a credential.

use crate::VaultError;
use mail_domain::{Retry, Retryable};
use mail_net::{Failure, NetError};
use std::time::Duration;

/// A credential could not be read, kept, renewed or minted.
#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    /// The vault said no. What it asks of the person is [`SecretTrouble::of`]'s to say.
    #[error("secret store: {0}")]
    Vault(#[from] VaultError),
    /// The issuer or the sign-in said no, or what was kept is not what the caller needs.
    #[error("secret store: {0}")]
    Secrets(#[source] Failure),
    /// A file the credentials' configuration lives in could not be read or written.
    #[error("io: {0}")]
    Io(#[source] Failure),
    /// The issuer could not be reached, or the connection to it failed.
    #[error(transparent)]
    Net(#[from] NetError),
}

impl CredentialError {
    /// The issuer, or the way to it, did not answer.
    pub(crate) fn connect(why: Failure) -> Self {
        CredentialError::Net(NetError::Connect(why))
    }
}

impl Retryable for CredentialError {
    fn retry(&self) -> Retry {
        match self {
            // Missing is a sign-in to ask for; a locked keyring is a wait (`SecretTrouble`).
            CredentialError::Vault(_) | CredentialError::Secrets(_) => {
                SecretTrouble::of(self).retry()
            }
            CredentialError::Io(_) => Retry::After(Duration::from_secs(5)),
            CredentialError::Net(error) => error.retry(),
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

    /// What `failure`, the vault's, asks of the person. For a caller that holds the failure
    /// inside an error of its own.
    pub fn of_failure(failure: &Failure) -> Self {
        std::error::Error::source(failure)
            .and_then(|source| source.downcast_ref::<VaultError>())
            .map_or(SecretTrouble::Absent, Self::of_vault)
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

    #[test]
    fn a_failure_that_holds_the_vaults_error_is_read_as_it() {
        let held = |error: VaultError| Failure::caused(error);
        assert_eq!(
            SecretTrouble::of_failure(&held(VaultError::Locked)),
            SecretTrouble::Unreachable("the keyring is locked")
        );
        assert_eq!(
            SecretTrouble::of_failure(&held(VaultError::NotFound)),
            SecretTrouble::Absent
        );
        assert_eq!(
            SecretTrouble::of_failure(&Failure::said("no such thing")),
            SecretTrouble::Absent
        );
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
