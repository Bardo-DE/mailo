//! A message as the reader shows it: the body rendered for its sandboxed frame, and the cache of
//! those renderings the front-end owns; and what the reader finds out about one message beyond
//! its body (its checks, an invitation, a read receipt, a list's way out, OpenPGP or S/MIME),
//! with the caches of those answers in a [`Looks`] the front-end owns.
//!
//! No window is in here. What is drawn around the frame, and the words, are the front-end's.

mod frames;
mod looks;
mod seal;

pub use frames::{Frames, render};
pub use looks::Looks;

use crate::error::Logged;
use mail_domain::{Body, Message, MessageId};
use mail_store::{Reads, StoreError};

/// Why a message, a thread or a conversation could not be used as asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MessageError {
    /// Only what the list shows is stored: the body, or part of it, has not been downloaded.
    #[error("that message has not been downloaded yet")]
    NotDownloaded,
    /// No message of the thread has been downloaded.
    #[error("no message in that thread has been downloaded yet")]
    ThreadNotDownloaded,
    #[error("the message has no Message-ID to be found by")]
    NoMessageId,
    #[error("{0} is neither a message nor a thread")]
    NeitherMessageNorThread(uuid::Uuid),
    #[error("thread {0} holds no messages")]
    EmptyThread(uuid::Uuid),
    #[error("that conversation has no messages")]
    EmptyConversation,
    #[error("that message offers no way to unsubscribe (it has no usable List-Unsubscribe header)")]
    NothingOffered,
}

impl MessageError {
    /// The step that mends this failure, when there is one: the front end words it.
    pub fn remedy(&self) -> Option<mail_logic::remedy::Remedy> {
        match self {
            MessageError::NotDownloaded | MessageError::ThreadNotDownloaded => {
                Some(mail_logic::remedy::Remedy::Sync)
            }
            _ => None,
        }
    }
}

/// [`read::message`](crate::read::message), one that came with HTML alone having the words of that as its text.
pub async fn worded(reads: &mut impl Reads, id: MessageId) -> Result<Option<Message>, StoreError> {
    let mut found = crate::read::message(reads, id).await?;
    if let Some(Message {
        body: Body::Present { text, raw },
        ..
    }) = &mut found
        && text.is_none()
    {
        *text = crate::read::blob(reads, raw)
            .await
            .or_log("a message's own bytes are not here")
            .and_then(|bytes| mail_domain::mime::parse::readable_text(&bytes));
    }
    Ok(found)
}
