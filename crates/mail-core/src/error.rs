//! Core's failures: the crates below it, and one enum per module for what core itself refuses.
//!
//! [`CoreError`] wraps what the store, the runtime and the pure crates report, by `#[from]`, so a
//! function here that only passes a failure on writes `?`. What core refuses to do is the error
//! of the module that refuses it ([`AttachError`](crate::attach::AttachError),
//! [`DraftError`](crate::compose::DraftError), ...), held here by `#[from]` too, so a caller can
//! match on the variant. Each is data: the words are the `Display`, and what to type or click
//! about it is a [`Remedy`], which the front end words.

use crate::account::AccountError;
use crate::attach::AttachError;
use crate::compose::DraftError;
use crate::config::ConfigError;
use crate::contacts::ContactError;
use crate::invite::InviteError;
use crate::message::MessageError;
use crate::profile::ProfileError;
use crate::receipt::ReceiptError;
use crate::rules::RuleError;
use crate::sync::SyncError;
use crate::transfer::TransferError;
use mail_domain::{Retry, Retryable};
use mail_logic::act::Refused;
use mail_logic::remedy::Remedy;
use std::path::{Path, PathBuf};

/// Something core was asked to do could not be done.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CoreError {
    // ---- the crates below
    #[error(transparent)]
    Store(#[from] mail_store::StoreError),
    #[error(transparent)]
    Runtime(#[from] crate::runtime::RuntimeError),
    #[error(transparent)]
    Mime(#[from] mail_domain::mime::MimeError),
    #[error(transparent)]
    Proto(#[from] mail_proto::ProtoError),
    #[error(transparent)]
    Pim(#[from] mail_domain::pim::PimError),
    #[error(transparent)]
    Time(#[from] mail_logic::snooze::TimeError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Regex(#[from] regex::Error),
    #[error(transparent)]
    Vault(#[from] mail_auth::VaultError),
    #[error(transparent)]
    Calendar(#[from] mail_domain::calendar::CalendarError),
    /// A push relay's address that cannot be one (`sync::graph_push::set_relay`).
    #[error(transparent)]
    Relay(#[from] mail_backends::graph::relay::RelayRefused),
    #[error(transparent)]
    ProfileId(#[from] mail_logic::profile::NotAProfileId),
    /// A recipient the box could not read as an address.
    #[error(transparent)]
    Address(#[from] mail_domain::ParseAddressError),
    #[error(transparent)]
    Pgp(#[from] crate::pgp::PgpError),
    #[error(transparent)]
    Smime(#[from] crate::smime::SmimeError),

    // ---- files
    /// A file or directory that would not cooperate, named by its path.
    #[error("{}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// An I/O error on a stream or a file the caller already named.
    #[error(transparent)]
    Stream(#[from] std::io::Error),

    // ---- what core's modules refuse
    /// A change asked of mail that was not made ([`crate::act`]).
    #[error(transparent)]
    Act(#[from] Refused),
    #[error(transparent)]
    Message(#[from] MessageError),
    #[error(transparent)]
    Attachment(#[from] AttachError),
    #[error(transparent)]
    Account(#[from] AccountError),
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Invite(#[from] InviteError),
    #[error(transparent)]
    Receipt(#[from] ReceiptError),
    #[error(transparent)]
    Draft(#[from] DraftError),
    #[error(transparent)]
    Rule(#[from] RuleError),
    #[error(transparent)]
    Transfer(#[from] TransferError),
    #[error(transparent)]
    Contact(#[from] ContactError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Sync(#[from] SyncError),
}

impl CoreError {
    /// The step that mends this failure, when there is one: the front end words it.
    pub fn remedy(&self) -> Option<Remedy> {
        match self {
            CoreError::Account(error) => error.remedy(),
            CoreError::Message(error) => error.remedy(),
            CoreError::Invite(error) => error.remedy(),
            CoreError::Draft(error) => error.remedy(),
            CoreError::Transfer(error) => error.remedy(),
            CoreError::Pgp(error) => error.remedy(),
            CoreError::Smime(error) => error.remedy(),
            _ => None,
        }
    }

    /// A credential of `address` that could not be read: a sign-in to ask for when it is not
    /// there, a wait when the keyring did not answer ([`mail_auth::SecretTrouble`] decides).
    pub(crate) fn unread_credential(
        address: &str,
        auth: &mail_domain::AuthPlan,
        trouble: mail_auth::SecretTrouble,
    ) -> Self {
        match trouble {
            mail_auth::SecretTrouble::Absent => AccountError::NoCredential {
                address: address.to_owned(),
                auth: auth.clone(),
            }
            .into(),
            mail_auth::SecretTrouble::Unreachable(why) => AccountError::KeyringUnreachable {
                address: address.to_owned(),
                why,
            }
            .into(),
        }
    }

    /// For `map_err` on a file operation: `{path}: {error}`.
    pub fn at(path: impl AsRef<Path>) -> impl FnOnce(std::io::Error) -> CoreError {
        let path = path.as_ref().to_path_buf();
        move |source| CoreError::Io { path, source }
    }
}

pub(crate) use crate::runtime::Logged;

impl From<mail_auth::CredentialError> for CoreError {
    fn from(error: mail_auth::CredentialError) -> Self {
        CoreError::Runtime(error.into())
    }
}

impl From<crate::runtime::unsubscribe::UnsubscribeFailure> for CoreError {
    fn from(failure: crate::runtime::unsubscribe::UnsubscribeFailure) -> Self {
        CoreError::Runtime(crate::runtime::RuntimeError::Unsubscribe(failure))
    }
}

impl Retryable for CoreError {
    fn retry(&self) -> Retry {
        match self {
            CoreError::Store(e) => e.retry(),
            CoreError::Runtime(e) => e.retry(),
            CoreError::Mime(e) => e.retry(),
            CoreError::Proto(e) => mail_backends::proto_retry(e),
            CoreError::Vault(e) => mail_auth::SecretTrouble::of_vault(e).retry(),
            CoreError::Account(AccountError::KeyringUnreachable { why, .. }) => {
                mail_auth::SecretTrouble::Unreachable(why).retry()
            }
            CoreError::Sync(SyncError::Pass { retry, .. }) => retry.clone(),
            // A refusal of ours, or a fact about bytes already in hand: asking again gets the
            // same answer.
            _ => Retry::Fatal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_auth::{SecretTrouble, VaultError};

    fn read_failed(why: VaultError) -> SecretTrouble {
        SecretTrouble::of_vault(&why)
    }

    /// A locked keyring asked the person to sign in again, which fixed nothing: only a missing
    /// credential is a sign-in, and a keyring that did not answer is waited for, in its own words.
    #[test]
    fn a_locked_keyring_is_a_wait_and_only_a_missing_credential_is_a_sign_in() {
        let auth = mail_domain::AuthPlan::OAuth {
            issuer: mail_domain::OAuthIssuer::Google,
            scopes: Vec::new(),
        };
        let missing = CoreError::unread_credential(
            "a@example.test",
            &auth,
            read_failed(VaultError::NotFound),
        );
        assert!(
            matches!(
                missing,
                CoreError::Account(AccountError::NoCredential { .. })
            ),
            "{missing:?}"
        );
        // A missing credential keeps the answer it had: no waiting, the sign-in is the way on.
        assert!(!matches!(missing.retry(), Retry::After(_)), "{missing:?}");

        let locked =
            CoreError::unread_credential("a@example.test", &auth, read_failed(VaultError::Locked));
        assert_eq!(locked.to_string(), "a@example.test: the keyring is locked");
        assert!(matches!(locked.retry(), Retry::After(_)), "{locked:?}");
        assert_eq!(locked.remedy(), None);

        let unavailable = CoreError::unread_credential(
            "a@example.test",
            &auth,
            read_failed(VaultError::Unavailable(None)),
        );
        assert_eq!(
            unavailable.to_string(),
            "a@example.test: the keyring is not reachable"
        );
        assert!(matches!(unavailable.retry(), Retry::After(_)));
    }
}
