//! Work for the server queued: an intent of the person's, addressed to where the server holds the
//! messages it is about.

use jiff::Timestamp;
use mail_domain::{AccountId, BlobHash, OutboxId, Patch, ProtoOp, RemoteIntent, UndoId};
use mail_store::outbox::{self, Queued, resolve};
use mail_store::{StoreError, Write, remote};

/// Queues `intent` for `account` as an entry due at `now`, with `undo` kept to put the local
/// change back should the server refuse the work for good, and `forward` naming the act it was
/// queued for. The entry made, or `None` when there was nothing to ask of the server: every
/// message the intent names is local to this computer, or it files or copies into a label that is
/// not there. Nothing is written then.
///
/// What the entry asks is [`resolve`]d first: pointed at every address the server holds for the
/// messages, a label as the name the server knows it by. The blobs `undo` would restore are
/// kept as long as the entry is, and the changes the intent makes are pending on each message
/// until the server confirms them.
///
/// A deletion ([`RemoteIntent::Destroy`]) removes the messages once it is queued, their addresses
/// kept as tombstones waiting on the entry, so the server is still sent them. It is queued before
/// the patch that deletes the messages is written, which finds them gone.
pub async fn enqueue(
    write: &mut Write,
    account: &AccountId,
    intent: RemoteIntent,
    undo: &Patch,
    forward: Option<UndoId>,
    now: Timestamp,
) -> Result<Option<OutboxId>, StoreError> {
    let Some((op, messages)) = resolve(write, account, &intent).await? else {
        return Ok(None);
    };
    let undo_blobs = mail_logic::commit::restored_blobs(undo);
    let id = outbox::enqueue(
        write,
        &Queued {
            account,
            op: &op,
            intent: &intent,
            raw: raw_of(&op),
            messages: &messages,
            undo,
            undo_blobs: &undo_blobs,
            forward,
            now,
        },
    )
    .await?;
    if matches!(intent, RemoteIntent::Destroy { .. }) {
        remote::delete_messages(write, account, &messages, Some(id)).await?;
    }
    Ok(Some(id))
}

/// The blob of the bytes an operation sends or uploads, if it does.
fn raw_of(op: &ProtoOp) -> Option<BlobHash> {
    match op {
        ProtoOp::Submit { raw, .. } | ProtoOp::Append { raw, .. } => Some(*raw),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
