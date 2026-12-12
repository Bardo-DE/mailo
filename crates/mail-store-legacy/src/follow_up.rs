//! The reminder a composer holds for a message that has not left.

use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{DraftId, RfcMessageId, ThreadId};

/// A composer's reminder, waiting for its message to leave (migration 0027).
///
/// It belongs on a conversation only once the message is on its way, so it is kept here, by the
/// draft, until then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowUpHold {
    pub draft: DraftId,
    pub account: AccountId,
    /// The `Message-ID` the message goes with.
    pub message_id: RfcMessageId,
    /// The conversation a reply answers.
    pub thread: Option<ThreadId>,
    pub at: Timestamp,
    /// When the message leaves.
    pub set: Timestamp,
}
