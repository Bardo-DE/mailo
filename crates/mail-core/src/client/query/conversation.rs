//! One conversation, whole: its summary and every message in it.

use crate::client::{Changed, ClientError, Query, Watch};
use jiff::Timestamp;
use mail_domain::{EmailAddress, Message, ThreadId, ThreadSummary};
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
    /// The addresses the person sends from on its account, aliases too, as they were when the
    /// conversation was last read: a change of them alone does not read it again.
    pub own: Vec<EmailAddress>,
}

impl Messages {
    /// Whether `message` was written by the person, from any address of its account.
    pub fn sent(&self, message: &Message) -> bool {
        message
            .from
            .as_ref()
            .is_some_and(|from| self.own.iter().any(|own| own.key() == from.email.key()))
    }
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
        let Some((summary, messages)) = crate::read::conversation(read, self.0).await? else {
            return Ok(None);
        };
        let own = crate::receipt::senders(read, &summary.account).await;
        Ok(Some(Messages {
            summary,
            messages,
            own,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::Messages;
    use mail_domain::testing::{message, summary};

    /// A message from any of the account's addresses is the person's, an alias as much as the
    /// one signed in with; one from another account of theirs came to this one.
    #[test]
    fn a_message_is_sent_from_any_address_of_its_account() {
        let held = Messages {
            summary: summary(),
            messages: vec![],
            own: ["me@example.test", "alias@example.test"]
                .map(|address| address.parse().unwrap())
                .into(),
        };
        for (from, sent) in [
            ("me@example.test", true),
            ("Alias@Example.test", true),
            ("my-other@example.test", false),
        ] {
            assert_eq!(held.sent(&message(1, from, "s", "t")), sent, "{from}");
        }
    }
}
