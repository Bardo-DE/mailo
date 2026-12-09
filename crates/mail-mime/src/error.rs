//! Why bytes could not be read, or a message could not be built from what was given.
//!
//! A fact about the bytes, never the network, so it answers [`Retryable`] with a fatal verdict:
//! asking again re-runs the same failure on the same input.

use mail_domain::{Retry, Retryable};

/// Something in the message, or in what we were asked to build, did not hold together.
///
/// Never a panic: every byte reaching this crate came off a network a stranger controls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MimeError {
    #[error("message could not be parsed: {0}")]
    Unparseable(String),
    #[error("required header missing: {0}")]
    MissingHeader(&'static str),
    #[error("attachment {0} was referenced but not supplied")]
    MissingPart(String),
    #[error("cannot build a message with no recipients")]
    NoRecipients,
}

impl Retryable for MimeError {
    fn retry(&self) -> Retry {
        // All of these are facts about the bytes or the keys, not about the network. Retrying re-runs the
        // same failure on the same input forever.
        Retry::Fatal(self.to_string())
    }
}
