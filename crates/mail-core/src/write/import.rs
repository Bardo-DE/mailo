//! Keeping messages no server holds: mail imported from a file, or a message uploaded to a
//! server that did not say what uid it got.

use jiff::Timestamp;
use mail_domain::{
    AccountId, Change, ChangeId, Import, LabelId, LabelOrigin, Membership, Message, MessageId,
    Patch,
};
use mail_store::{StoreError, Write, message};

use super::ingest::{Done, label_named, learn_message, note_via, put_messages};

/// Keeps `import`'s messages, each once: a message the account already holds, by its key, is not
/// written again, so the same file imported twice adds nothing.
///
/// The message half of an ingest without the server address, so nothing done to the mail later
/// is queued for a server, and with each label by name made the person's own
/// ([`LabelOrigin::User`]) where the account has none. The labels of a message held already only
/// grow: the same message found in two folders of an export is one message with both labels.
/// The address book learns from imported mail as from synced mail, once per message.
///
/// What changed is the patch; the caller commits.
pub async fn import(
    write: &mut Write,
    account: &AccountId,
    import: Import,
    now: Timestamp,
) -> Result<Patch, StoreError> {
    let mut done = Done::default();
    let messages: Vec<&Message> = import.messages.iter().map(|kept| &kept.message).collect();
    let puts = put_messages(write, account, &messages, now, &mut done).await?;
    for (kept, put) in import.messages.iter().zip(puts) {
        let id = put.id();
        learn_message(write, account, id, &kept.message, kept.raw).await?;
        note_via(write, id, &kept.message.body, kept.raw).await?;
        let changes = labelled(write, account, id, &kept.labels).await?;
        let thread = message::thread_of(write, id).await?;
        done.record(thread.filter(|_| !changes.is_empty()), changes);
    }
    Ok(Patch {
        id: ChangeId::generate(),
        changes: done.changes,
    })
}

/// Puts the labels called `names` on a message that has not got them, and says which it put on.
async fn labelled(
    write: &mut Write,
    account: &AccountId,
    id: MessageId,
    names: &[String],
) -> Result<Vec<Change>, StoreError> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut wanted: Vec<LabelId> = Vec::new();
    for name in names {
        wanted.push(label_named(write, account, name, LabelOrigin::User).await?);
    }
    let held = message::get(write, id)
        .await?
        .map_or_else(Vec::new, |stored| stored.record.labels);
    let changes = mail_logic::ingest::labels_added(id, &held, &wanted);
    let adds: Vec<(MessageId, LabelId, Membership)> = changes
        .iter()
        .filter_map(|change| match change {
            Change::MessageLabel(message, label, membership) => {
                Some((*message, *label, *membership))
            }
            _ => None,
        })
        .collect();
    message::change_labels(write, &adds).await?;
    Ok(changes)
}

#[cfg(test)]
mod tests;
