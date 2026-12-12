//! A composer's reminder, held until its message has left.

use crate::error::{CoreError, Logged};
use crate::message::MessageError;
use jiff::Timestamp;
use mail_domain::{Draft, DraftId, SendState, ThreadId};
use mail_store::{Reads, Store, StoreError, Write};

/// A composer's reminder, waiting for its message to leave.
pub use mail_store::draft::Held;

/// Hold a reminder for `draft`, which has just been queued as `raw` to leave at `set`, replacing
/// whatever it held before. A draft that asked for none lets any earlier one go. One transaction
/// of its own.
pub async fn after_queue(
    store: &Store,
    draft: &Draft,
    raw: &[u8],
    at: Option<Timestamp>,
    set: Timestamp,
) -> Result<(), CoreError> {
    let held = match at {
        Some(at) => {
            let parsed = mail_domain::mime::parse(raw)?;
            let message_id = parsed
                .rfc_message_id
                .ok_or(CoreError::from(MessageError::NoMessageId))?;
            Some((at, message_id))
        }
        None => None,
    };
    let mut write = store.write().await?;
    release(&mut write, draft.id).await?;
    if let Some((at, message_id)) = held {
        let thread = match draft.in_reply_to {
            Some(parent) => crate::read::message(&mut write, parent)
                .await
                .or_log("a message could not be read")
                .flatten()
                .map(|parent| parent.thread),
            None => None,
        };
        hold(
            &mut write,
            &Held {
                draft: draft.id,
                account: draft.account.clone(),
                message_id,
                thread,
                at,
                set,
            },
        )
        .await?;
    }
    write.commit().await?;
    Ok(())
}

/// Keep `held` until its message has left.
pub async fn hold(write: &mut Write, held: &Held) -> Result<(), StoreError> {
    mail_store::draft::hold(write, held).await
}

/// Let a draft's held reminder go: its send was taken back, or sent again without one.
pub async fn release(write: &mut Write, draft: DraftId) -> Result<(), StoreError> {
    mail_store::draft::release(write, draft).await.map(|_| ())
}

/// Every held reminder. What cannot be read is logged and lists nothing.
pub async fn held(reads: &mut impl Reads) -> Vec<Held> {
    mail_store::draft::held(reads)
        .await
        .or_log_default("the held reminders could not be read")
}

/// The conversation a held reminder now belongs on, once its message has left: the one its sent
/// copy landed in, or for a reply, the one it answers once the outbox has sent it.
pub(super) async fn landed(
    reads: &mut impl Reads,
    held: &Held,
) -> Result<Option<ThreadId>, StoreError> {
    if let Some(thread) =
        mail_store::message::thread_by_rfc_id(reads, &held.account, &held.message_id).await?
    {
        return Ok(Some(thread));
    }
    let sent = matches!(
        crate::read::draft(reads, held.draft)
            .await?
            .map(|draft| draft.state),
        Some(SendState::Sent { .. })
    );
    Ok(held.thread.filter(|_| sent))
}
