//! Why a call on the client did not do what it was asked: one error for every call, in words a
//! front end can show, with the few kinds a front end answers differently told apart.
//!
//! The crates below the client each have their own failures (a store's, the core's, a protocol's);
//! a caller of the client names none of them. It reads the words ([`CallError`]'s `Display`), asks
//! which step mends it ([`CallError::remedy`]) and, for the handful of failures it has something
//! of its own to say about, matches [`CallError::fault`].

use crate::CoreError;
use crate::account::AccountError;
use crate::attach::AttachError;
use crate::compose::DraftError;
use crate::sync::SyncError;
use mail_backends::graph::relay::RelayRefused;
use mail_domain::{DraftId, ParseAddressError};
use mail_logic::act::Refused;
use mail_logic::remedy::Remedy;
use mail_store::StoreError;

/// The failures a caller answers in its own way. Every other failure is [`Fault::Other`]: said in
/// its own words, and nothing more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The file is not a picture a message body can show.
    NotAnInlineImage,
    /// The pictures in the body would come to more than a message may carry.
    InlineImagesTooBig,
    /// The draft is on its way out; what goes out was frozen when it was sent.
    DraftOnItsWay,
    /// A server, incoming or for sending, was reached and would not take the sign-in.
    SignInRefused,
    /// The incoming server could not be reached to try the sign-in.
    ServerUnreachable,
    /// The keyring is locked, or there is none to reach.
    KeyringUnreachable,
    /// The push relay's address cannot be one.
    Relay(RelayRefused),
    /// The attachment was left on the server and is fetched when opened.
    AttachmentOnServer,
    /// The message has no attachment of that number.
    NoAttachment,
    /// There is no such draft (any more).
    NoDraft,
    /// There is no such message (any more).
    NoMessage,
    /// What was typed for an address is not one; what was typed.
    NotAnAddress(String),
    /// The account already sends as this address.
    AlreadySendsAs(String),
    /// A change asked of mail that was not made.
    Refused(Refused),
    /// Anything else.
    Other,
}

/// A call on the client that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    fault: Fault,
    said: String,
    remedy: Option<Remedy>,
}

impl CallError {
    /// A failure of kind `fault`, in `said`.
    pub fn new(fault: Fault, said: impl Into<String>) -> Self {
        CallError {
            fault,
            said: said.into(),
            remedy: None,
        }
    }

    /// The same failure, with the step that mends it.
    pub fn mended_by(mut self, remedy: Remedy) -> Self {
        self.remedy = Some(remedy);
        self
    }

    /// There is no draft `id`.
    pub fn no_draft(id: DraftId) -> Self {
        CallError::new(Fault::NoDraft, format!("no such draft: {id}"))
    }

    /// What kind of failure this is.
    pub fn fault(&self) -> &Fault {
        &self.fault
    }

    /// The step that mends it, when there is one: the front end words it.
    pub fn remedy(&self) -> Option<&Remedy> {
        self.remedy.as_ref()
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.said)
    }
}

impl std::error::Error for CallError {}

impl From<CallError> for String {
    fn from(error: CallError) -> Self {
        error.said
    }
}

impl From<CoreError> for CallError {
    fn from(error: CoreError) -> Self {
        let fault = match &error {
            CoreError::Address(
                ParseAddressError::Empty(typed)
                | ParseAddressError::NotAnAddress(typed)
                | ParseAddressError::Whitespace(typed),
            ) => Fault::NotAnAddress(typed.clone()),
            CoreError::Draft(DraftError::AlreadySendsAs { address }) => {
                Fault::AlreadySendsAs(address.clone())
            }
            CoreError::Draft(DraftError::NotAnInlineImage { .. }) => Fault::NotAnInlineImage,
            CoreError::Draft(DraftError::InlineImagesTooBig { .. }) => Fault::InlineImagesTooBig,
            CoreError::Draft(DraftError::OnItsWay) => Fault::DraftOnItsWay,
            CoreError::Sync(SyncError::SignInRefused { .. } | SyncError::SendingRefused { .. }) => {
                Fault::SignInRefused
            }
            CoreError::Sync(SyncError::ServerUnreachable { .. }) => Fault::ServerUnreachable,
            CoreError::Vault(why)
                if matches!(
                    mail_auth::SecretTrouble::of_vault(why),
                    mail_auth::SecretTrouble::Unreachable(_)
                ) =>
            {
                Fault::KeyringUnreachable
            }
            CoreError::Account(AccountError::KeyringUnreachable { .. }) => {
                Fault::KeyringUnreachable
            }
            CoreError::Act(refused) => Fault::Refused(*refused),
            CoreError::Relay(refused) => Fault::Relay(refused.clone()),
            CoreError::Attachment(AttachError::OnServer { .. }) => Fault::AttachmentOnServer,
            CoreError::Attachment(AttachError::NoAttachment { .. }) => Fault::NoAttachment,
            CoreError::Store(StoreError::NotFound { what: "draft" }) => Fault::NoDraft,
            CoreError::Store(StoreError::NotFound { what: "message" }) => Fault::NoMessage,
            _ => Fault::Other,
        };
        CallError {
            fault,
            said: error.to_string(),
            remedy: error.remedy(),
        }
    }
}

/// What the lower crates' failures say, through [`CoreError`], which wraps each of them.
macro_rules! through_core {
    ($($lower:ty),+) => {$(
        impl From<$lower> for CallError {
            fn from(error: $lower) -> Self {
                CoreError::from(error).into()
            }
        }
    )+};
}

through_core!(
    crate::compose::SendError,
    crate::pgp::PgpError,
    crate::smime::SmimeError
);

impl From<StoreError> for CallError {
    fn from(error: StoreError) -> Self {
        let fault = match &error {
            StoreError::NotFound { what: "draft" } => Fault::NoDraft,
            StoreError::NotFound { what: "message" } => Fault::NoMessage,
            _ => Fault::Other,
        };
        CallError {
            fault,
            said: error.to_string(),
            remedy: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountError;
    use crate::invite::InviteError;
    use crate::message::MessageError;

    /// A failure core can mend carries the step along; one that has none carries none.
    #[test]
    fn a_core_failure_keeps_its_words_and_its_step() {
        for failure in [
            CoreError::Account(AccountError::NoAccounts),
            CoreError::Message(MessageError::NotDownloaded),
            CoreError::Invite(InviteError::PublishedEvent),
            CoreError::Draft(DraftError::NoIdentityToSendAs),
        ] {
            let words = failure.to_string();
            let call = CallError::from(failure);
            assert_eq!(call.to_string(), words);
            assert!(call.remedy().is_some(), "no step for {words}");
        }
        let plain = CallError::from(CoreError::from(MessageError::NoMessageId));
        assert_eq!(plain.remedy(), None);
        assert_eq!(plain.fault(), &Fault::Other);
    }

    /// The failures a front end answers in its own way are told apart.
    #[test]
    fn the_failures_a_caller_answers_are_told_apart() {
        let call = |failure| CallError::from(failure).fault().clone();
        assert_eq!(
            call(CoreError::from(DraftError::OnItsWay)),
            Fault::DraftOnItsWay
        );
        assert_eq!(
            call(CoreError::from(DraftError::NotAnInlineImage {
                name: "a".into()
            })),
            Fault::NotAnInlineImage
        );
        assert_eq!(
            call(CoreError::Relay(RelayRefused::NotHttps)),
            Fault::Relay(RelayRefused::NotHttps)
        );
        for why in [
            mail_auth::VaultError::Locked,
            mail_auth::VaultError::Unavailable(Some("no service".into())),
        ] {
            assert_eq!(call(CoreError::Vault(why)), Fault::KeyringUnreachable);
        }
        assert_eq!(
            CallError::no_draft(DraftId::generate()).fault(),
            &Fault::NoDraft
        );
    }
}
