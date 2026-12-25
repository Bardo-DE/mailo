//! What Microsoft Graph's drivers refuse and fail with, as data.
//!
//! Each variant carries the facts (a status, a path, a size), and [`Retryable::retry`] decides
//! from the variant what is done about it. The words are the `Display`, for a log or a window to
//! show; nothing is decided from them.

use mail_domain::{Retry, Retryable};
use mail_net::refusal::{Class, WAIT, classify};
use std::fmt;
use std::time::Duration;

/// How long a subscription Graph would not make, or the tenant does not allow, is left alone.
const SUBSCRIPTION_WAIT: Duration = Duration::from_secs(6 * 3600);

/// Which request was refused, which decides what a `401` or `403` means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Asked {
    /// `sendMail`, which needs `Mail.Send`.
    SendMail,
    /// A draft, its attachments, or its send, which need `Mail.ReadWrite` as well.
    Draft,
    /// A `PUT` to an upload session's own address, which is not shown the token.
    Upload,
    /// A read of mail, or a change to it, which needs `Mail.ReadWrite`.
    Mail,
    /// The mailbox's automatic replies, which need `MailboxSettings.ReadWrite`.
    AutomaticReplies,
    /// A read of contacts, which needs `Contacts.Read`.
    Contacts,
    /// A subscription to change notifications; `doing` says what was being done to it.
    Subscription { doing: &'static str },
}

impl Asked {
    /// The permission a `403` to this request says the sign-in lacks.
    pub fn permission(self) -> Option<&'static str> {
        match self {
            Asked::SendMail => Some("Mail.Send"),
            Asked::Draft | Asked::Mail => Some("Mail.ReadWrite"),
            Asked::AutomaticReplies => Some("MailboxSettings.ReadWrite"),
            Asked::Contacts => Some("Contacts.Read"),
            Asked::Upload | Asked::Subscription { .. } => None,
        }
    }
}

/// Microsoft Graph refused, or could not be used as asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GraphError {
    /// Graph answered a request with a status that is not acceptance.
    #[error(transparent)]
    Refused(Refused),
    #[error("Microsoft Graph created the draft and did not say what it is called")]
    DraftUnnamed,
    /// The listing of drafts was not whole, so nothing is decided from it.
    #[error("Microsoft Graph did not list the whole of the Drafts folder")]
    DraftsUnlisted,
    #[error("Microsoft Graph opened an upload session and gave no address for it")]
    NoUploadAddress,
    /// The upload address is plain HTTP under an HTTPS Graph, which would send the attachment, and
    /// the address's own authorization, in the clear.
    #[error("Microsoft Graph gave an upload address that is not HTTPS: {0}")]
    UploadNotHttps(String),
    #[error(
        "Microsoft Graph kept asking for more of {name} than there is ({offset} of {total} bytes)"
    )]
    UploadNeverEnds {
        name: String,
        offset: usize,
        total: usize,
    },
    /// The message is larger than Graph sends. Sizes are in megabytes.
    #[error(
        "the message is {megabytes} MB, and Microsoft Graph sends at most {limit} MB. Send it \
         with a smaller attachment, or share the file by link."
    )]
    MessageTooLarge { megabytes: u64, limit: u64 },
    /// The message's text alone is larger than one request. Sizes are in megabytes.
    #[error(
        "its text alone is {megabytes} MB, and Microsoft Graph takes at most {limit} MB in one \
         request. Send it with a smaller attachment, or share the file by link."
    )]
    TextTooLarge { megabytes: u64, limit: u64 },
    #[error("Microsoft Graph lists no folder called {0}")]
    NoFolder(String),
    /// Something this client will not ask of Graph, and what it was.
    #[error("not done through Microsoft Graph: {0}")]
    NotDone(String),
    #[error("Microsoft Graph will not start a delta of {path}")]
    DeltaWontStart { path: String },
    #[error("Microsoft Graph did not say which subscription it made")]
    SubscriptionUnnamed,
    /// The push relay answered a request with a status that is not acceptance.
    #[error("the push relay refused ({status}): {said}")]
    RelayRefused { status: u16, said: String },
    #[error("no push relay is set for this account")]
    NoRelay,
    #[error("the push relay {text}: {source}")]
    BadRelay {
        text: String,
        #[source]
        source: super::relay::RelayRefused,
    },
    #[error("the account has no Microsoft Graph sign-in to subscribe with")]
    NoSignIn,
    #[error("the push relay was changed")]
    RelayChanged,
    #[error("the push relay refused a key it had just registered")]
    RelayKeyRefused,
}

/// Graph answered a request with a status that is not acceptance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub asked: Asked,
    pub status: u16,
    /// Graph's own error code and message, or the start of the body when it is not Graph's shape.
    pub detail: String,
    /// The wait the response's `Retry-After` asked for.
    pub after: Option<Duration>,
}

/// What was refused, its status and Graph's words, and for a `403` the permission the sign-in
/// lacks.
impl std::error::Error for Refused {}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Refused {
            asked,
            status,
            detail,
            ..
        } = self;
        match asked {
            Asked::SendMail | Asked::Draft | Asked::Upload => write!(
                f,
                "Microsoft Graph refused the message ({status}): {detail}"
            )?,
            Asked::Mail => write!(f, "Microsoft Graph refused ({status}): {detail}")?,
            Asked::Contacts => write!(
                f,
                "Microsoft Graph refused the contacts ({status}): {detail}"
            )?,
            Asked::AutomaticReplies => write!(
                f,
                "Microsoft Graph did not change the automatic replies ({status}): {detail}"
            )?,
            Asked::Subscription { doing } => {
                write!(f, "Microsoft Graph refused to {doing} ({status}): {detail}")?
            }
        }
        if *status == 403
            && let Some(permission) = asked.permission()
        {
            write!(
                f,
                ". The sign-in does not carry Graph's {permission} permission: sign in to the \
                 account again and accept it, or ask an administrator to consent to it"
            )?;
        }
        Ok(())
    }
}

impl GraphError {
    /// A refusal of `asked`, from its status, Graph's error body and the wait it asked for.
    pub(crate) fn refused(
        asked: Asked,
        status: u16,
        body: &str,
        after: Option<Duration>,
    ) -> GraphError {
        GraphError::Refused(Refused {
            asked,
            status,
            detail: super::client::detail(body),
            after,
        })
    }
}

impl Retryable for GraphError {
    fn retry(&self) -> Retry {
        match self {
            GraphError::Refused(Refused {
                asked,
                status,
                after,
                ..
            }) => match (asked, status) {
                // The upload address authorizes itself; refused, the session has lapsed, and the
                // next attempt opens another.
                (Asked::Upload, 401 | 403) => Retry::After(WAIT),
                // Signed in, and not allowed: most often a permission was never consented to.
                (
                    Asked::SendMail
                    | Asked::Draft
                    | Asked::Mail
                    | Asked::AutomaticReplies
                    | Asked::Contacts,
                    403,
                ) => Retry::Fatal,
                // Most often the tenant does not allow subscriptions, or the notification address
                // was not reachable when Graph checked it: neither changes by asking again soon.
                (Asked::Subscription { .. }, 400 | 403) => Retry::After(SUBSCRIPTION_WAIT),
                // A refusal that is not the sign-in's or throttling's is asked again in a minute,
                // a permanent one included: the relay and the subscription come back on their own.
                (Asked::Subscription { .. }, status) => match classify(*status, *after) {
                    Class::Permanent => Retry::After(WAIT),
                    class => class.retry(),
                },
                // The token was not accepted (expired between the check and the call, or
                // revoked), throttling, a server's bad minute, or a request that will be refused
                // again.
                (_, status) => classify(*status, *after).retry(),
            },
            GraphError::DraftUnnamed
            | GraphError::NoUploadAddress
            | GraphError::UploadNeverEnds { .. }
            | GraphError::DraftsUnlisted => Retry::After(WAIT),
            GraphError::SubscriptionUnnamed => Retry::After(WAIT),
            GraphError::DeltaWontStart { .. } => Retry::After(Duration::from_secs(300)),
            GraphError::RelayRefused { status, .. } => {
                Retry::After(Duration::from_secs(if *status == 409 { 5 } else { 600 }))
            }
            GraphError::RelayKeyRefused => Retry::After(Duration::from_secs(600)),
            GraphError::RelayChanged => Retry::Now,
            GraphError::NoSignIn => Retry::NeedsReauth,
            GraphError::UploadNotHttps(_)
            | GraphError::MessageTooLarge { .. }
            | GraphError::TextTooLarge { .. }
            | GraphError::NoFolder(_)
            | GraphError::NotDone(_)
            | GraphError::NoRelay
            | GraphError::BadRelay { .. } => Retry::Fatal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_say_what_to_do() {
        let body = r#"{"error":{"code":"ErrorAccessDenied","message":"Access is denied."}}"#;
        let denied = GraphError::refused(Asked::SendMail, 403, body, None);
        let why = denied.to_string();
        assert!(
            why.contains("ErrorAccessDenied: Access is denied."),
            "{why}"
        );
        assert!(why.contains("Mail.Send"), "{why}");
        assert_eq!(denied.retry(), Retry::Fatal);
        assert_eq!(
            GraphError::refused(Asked::SendMail, 401, "", None).retry(),
            Retry::NeedsReauth
        );
        assert_eq!(
            GraphError::refused(Asked::SendMail, 429, "", Some(Duration::from_secs(7))).retry(),
            Retry::After(Duration::from_secs(7))
        );
    }
}
