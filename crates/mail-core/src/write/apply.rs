//! A patch written: each change of it as the table function that makes it.

use jiff::Timestamp;
use mail_domain::{AccountId, Change, Draft, Label, Message, Patch};
use mail_store::message::Put;
use mail_store::{StoreError, Write, draft, folder, label, message, remote, thread};

/// Writes the changes of `patch` in order, in the caller's transaction. `account` is the one the
/// patch is for, which the deletion of a message names the server addresses of; `now` is when a
/// message first stored is stamped and a message moved into Trash or Spam is binned from.
///
/// A change to a thread that is gone has nothing to change and is passed over, so a patch taken
/// back after the last message of a thread went still applies. A message the account holds is
/// not replaced by a [`Change::MessageUpsert`] of it: what is written of it is the read state,
/// star, flag colour, mailbox and labels the upsert carries, and its headers and parts stay as
/// they are.
pub async fn apply(
    write: &mut Write,
    account: &AccountId,
    patch: &Patch,
    now: Timestamp,
) -> Result<(), StoreError> {
    for change in &patch.changes {
        apply_change(write, account, change, now).await?;
    }
    Ok(())
}

async fn apply_change(
    write: &mut Write,
    account: &AccountId,
    change: &Change,
    now: Timestamp,
) -> Result<(), StoreError> {
    match change {
        Change::MessageRead(id, read) => message::set_read(write, &[*id], *read).await.map(drop),
        Change::MessageStar(id, star) => message::set_star(write, &[*id], *star).await.map(drop),
        Change::MessageFlag(id, hue) => message::set_flag(write, &[(*id, *hue)]).await.map(drop),
        Change::MessageMark(id, mark, membership) => {
            message::set_reply_marks(write, &[(*id, *mark, *membership)])
                .await
                .map(drop)
        }
        Change::MessageReport(id, report) => message::set_report(write, *id, *report).await,
        Change::MessageMailbox(id, role) => {
            message::set_role(write, &[*id], *role, now).await.map(drop)
        }
        Change::MessageLabel(id, label, membership) => {
            message::change_labels(write, &[(*id, *label, *membership)])
                .await
                .map(drop)
        }
        Change::ThreadSnooze(id, snooze) => {
            unless_gone(thread::set_snooze(write, *id, *snooze).await)
        }
        Change::ThreadPin(id, pin) => unless_gone(thread::set_pin(write, *id, *pin).await),
        Change::ThreadMute(id, mute) => unless_gone(thread::set_mute(write, *id, *mute).await),
        Change::ThreadFollowUp(id, follow_up) => {
            unless_gone(thread::set_follow_up(write, *id, *follow_up).await)
        }
        Change::MessageUpsert(held) => upsert_message(write, held, now).await,
        Change::MessageDelete(id) => remote::delete_messages(write, account, &[*id], None)
            .await
            .map(drop),
        Change::LabelUpsert(label) => upsert_label(write, label).await,
        Change::DraftUpsert(draft) => upsert_draft(write, draft).await,
        Change::DraftDelete(id) => draft::remove(write, *id).await.map(drop),
        Change::LabelRemove(id) => label::remove(write, *id).await.map(drop),
        Change::FolderUpsert(listed) => folder::put(write, &listed.account, listed).await,
        Change::FolderRemove(mailbox) => folder::remove(write, &mailbox.account, &mailbox.path)
            .await
            .map(drop),
        Change::FolderRename {
            from,
            to,
            delimiter,
        } => folder::rename(write, &from.account, &from.path, to, *delimiter).await,
    }
}

/// A thread that is not there is not an error: there is nothing left to change.
fn unless_gone(done: Result<(), StoreError>) -> Result<(), StoreError> {
    match done {
        Err(StoreError::NotFound { .. }) => Ok(()),
        other => other,
    }
}

/// Writes a message the account does not hold. One it holds keeps its headers and parts, and is
/// given the state the upsert carries.
async fn upsert_message(
    write: &mut Write,
    upserted: &Message,
    now: Timestamp,
) -> Result<(), StoreError> {
    match message::put(write, &message::Record::from(upserted), now).await? {
        Put::Inserted(_) | Put::Filled(_) => Ok(()),
        Put::Held(id) => {
            message::set_read(write, &[id], upserted.read).await?;
            message::set_star(write, &[id], upserted.star).await?;
            message::set_flag(write, &[(id, upserted.flag)]).await?;
            let marks: Vec<_> = upserted
                .marks
                .iter()
                .map(|mark| (id, mark, mail_domain::Membership::In))
                .collect();
            message::set_reply_marks(write, &marks).await?;
            message::set_role(write, &[id], upserted.mailbox, now).await?;
            let labels: Vec<_> = upserted
                .labels
                .iter()
                .map(|label| (id, *label, mail_domain::Membership::In))
                .collect();
            message::change_labels(write, &labels).await.map(drop)
        }
    }
}

/// Writes a label, or gives the one held by its id the name and colour of this one.
async fn upsert_label(write: &mut Write, wanted: &Label) -> Result<(), StoreError> {
    match label::get(write, wanted.id).await? {
        None => label::insert(write, wanted).await,
        Some(held) => {
            if held.name != wanted.name {
                label::rename(write, wanted.id, &wanted.name).await?;
            }
            if held.color != wanted.color {
                label::set_hue(write, wanted.id, wanted.color).await?;
            }
            Ok(())
        }
    }
}

/// Writes a draft, replacing the one held by its id. The `Reply-To` the draft held is kept: the
/// domain's draft has none to carry.
async fn upsert_draft(write: &mut Write, wanted: &Draft) -> Result<(), StoreError> {
    let mut record = draft::Record::from(wanted);
    if let Some(held) = draft::get(write, wanted.id).await? {
        record.reply_to = held.reply_to;
    }
    draft::put(write, &record).await
}

#[cfg(test)]
mod tests;
