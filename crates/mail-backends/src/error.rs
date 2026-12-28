//! Why a server did not do what was asked, and how each failure is handled.

use crate::{carddav, graph};
use mail_auth::{CredentialError, UnusableCredential};
use mail_domain::mime::MimeError;
use mail_domain::{Retry, Retryable};
use mail_net::NetError;
use mail_proto::{ProtoError, Refusal};
use std::time::Duration;

/// Why a server did not do what was asked.
///
/// Not `#[non_exhaustive]`: the engines say each kind in their own words
/// (`mail_core::runtime::RuntimeError`), and a new one does not build until they have.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("protocol: {0}")]
    Proto(#[from] ProtoError),
    #[error(transparent)]
    Credential(#[from] CredentialError),
    #[error(transparent)]
    Unusable(#[from] UnusableCredential),
    /// The server refused a token the issuer had just renewed: signing in again would not help.
    #[error("{0}: the server refused a sign-in the issuer has just renewed")]
    RefusedFresh(String),
    /// The message to send could not be read, so could not be put the way the server takes it.
    #[error("composing: {0}")]
    Compose(#[from] MimeError),
    #[error(transparent)]
    Graph(#[from] graph::GraphError),
    #[error(transparent)]
    CardDav(#[from] carddav::CardDavFailure),
    /// The list of folders named no inbox, on a server where every account has one: not a list
    /// to keep.
    #[error("the server listed no Inbox among its folders")]
    NoInbox,
    /// A message was handed over, and the server did not say whether it took it: the connection
    /// ended first, or it answered that part of what was asked was done. Sending it again may
    /// deliver it twice, so that is the person's to decide.
    #[error(
        "the server did not say whether it took this message, so it may have been sent. \
         Look in Sent before you send it again"
    )]
    Unanswered,
    #[error("cancelled")]
    Cancelled,
}

impl Error {
    /// This failure of an exchange that had handed a message over: [`Error::Unanswered`] where the
    /// server gave no answer that can be read, or a gateway gave up waiting for it, and as it is
    /// where it did answer, or was never reached.
    pub(crate) fn after_handing_over(self) -> Self {
        let never_reached = match &self {
            Error::Net(NetError::Connect { source, .. }) => source
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|e| e.is_connect() || e.is_builder()),
            _ => false,
        };
        match self {
            Error::Net(_) | Error::Proto(ProtoError::UnexpectedEof | ProtoError::Malformed(_))
                if !never_reached =>
            {
                Error::Unanswered
            }
            Error::Graph(graph::GraphError::Refused(refused))
                if mail_net::refusal::from_gateway(refused.status, refused.after) =>
            {
                Error::Unanswered
            }
            answered => answered,
        }
    }
}

impl From<mail_proto::jmap::MethodError> for Error {
    fn from(error: mail_proto::jmap::MethodError) -> Self {
        Error::Proto(error.into())
    }
}

impl Retryable for Error {
    fn retry(&self) -> Retry {
        match self {
            Error::Net(e) => e.retry(),
            Error::Proto(e) => proto_retry(e),
            Error::Credential(e) => e.retry(),
            Error::Unusable(_) => Retry::NeedsReauth,
            Error::Compose(e) => e.retry(),
            Error::Graph(e) => e.retry(),
            Error::CardDav(e) => e.retry(),
            Error::RefusedFresh(_) | Error::NoInbox | Error::Cancelled => Retry::Fatal,
            Error::Unanswered => Retry::Unanswered,
        }
    }
}

/// How a protocol failure is handled: mailo's policy over the facts [`ProtoError`] carries.
pub fn proto_retry(error: &ProtoError) -> Retry {
    match error {
        // A dropped connection is the common case and costs one reconnect.
        ProtoError::UnexpectedEof => Retry::Now,
        // Retrying cannot help; the user has to reauthenticate.
        ProtoError::AuthRejected(_) => Retry::NeedsReauth,
        // 4xx and its equivalents mean "not now". Greylisting is the common case and many
        // servers do it deliberately on first contact, so treating a transient refusal as fatal
        // would apply the undo patch and DISCARD the user's outgoing message.
        ProtoError::Refused {
            kind: Refusal::Transient,
            ..
        } => Retry::After(Duration::from_secs(60)),
        // The message is gone, or the server will refuse this forever. Undo the local change
        // rather than retrying into a loop.
        ProtoError::Refused {
            kind: Refusal::Permanent,
            ..
        }
        | ProtoError::Unsupported(_) => Retry::Fatal,
        // Backing off is the entire remedy, and hammering makes the lockout longer. An hour is
        // the floor when the server offers no hint, because Gmail's own lockouts are measured in
        // hours.
        ProtoError::Throttled { retry_after, .. } => {
            Retry::After(retry_after.unwrap_or(Duration::from_secs(3600)))
        }
        // Possibly our parser, possibly a transient truncation. Back off rather than hammering,
        // and keep the operation so a fix ships without data loss.
        ProtoError::Malformed(_) => Retry::After(Duration::from_secs(60)),
        // A failure this build does not know is not a reason to drop the user's change.
        _ => Retry::After(Duration::from_secs(60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server's own refusal of a message is not that nobody knows what became of it; a gateway's
    /// is, unless it was turning the request away.
    #[test]
    fn only_a_send_nobody_answered_for_may_have_been_done() {
        let graph = |status, after| {
            Error::Graph(graph::GraphError::Refused(graph::Refused {
                asked: graph::Asked::SendMail,
                status,
                detail: String::new(),
                after,
            }))
        };
        let wait = Some(Duration::from_secs(9));
        let cases = [
            (graph(502, None), true),
            (graph(504, None), true),
            (graph(504, wait), false),
            (graph(503, None), false),
            (graph(400, None), false),
            (Error::Net(NetError::Closed("the server")), true),
            (Error::Proto(ProtoError::UnexpectedEof), true),
            (Error::Proto(ProtoError::AuthRejected(String::new())), false),
            (Error::Cancelled, false),
        ];
        for (error, unanswered) in cases {
            let said = format!("{error:?}");
            let after = error.after_handing_over();
            assert_eq!(after.retry() == Retry::Unanswered, unanswered, "{said}");
        }
    }
}
