//! One conversation, whole: its summary and every message in it.

use crate::client::{Changed, ClientError, Query, Watch};
use jiff::Timestamp;
use mail_domain::{Message, ThreadId, ThreadSummary};
use mail_store::Read;

/// The conversation `ThreadId` is, with its messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conversation(pub ThreadId);

/// A conversation as it is held: its summary, and its messages in the order it keeps them,
/// oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Messages {
    pub summary: ThreadSummary,
    pub messages: Vec<Message>,
}

impl Query for Conversation {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    /// `None` when there is no such conversation: it was deleted, or its last message moved
    /// into another.
    type Output = Option<Messages>;

    /// The labels too: a message carries the labels it is filed under. Only this conversation's
    /// own changes count, and any change to the people it names.
    fn reads(&self, changed: &Changed) -> bool {
        changed.topics.threads.contains(&self.0) || changed.touches(Watch::LABELS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<Option<Messages>, ClientError> {
        Ok(crate::read::conversation(read, self.0)
            .await?
            .map(|(summary, messages)| Messages { summary, messages }))
    }
}
