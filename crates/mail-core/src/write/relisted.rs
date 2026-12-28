//! What a folder listed again from the start no longer holds: the server forgot how far the
//! listing had got, so nothing says what was deleted meanwhile.

use jiff::Timestamp;
use mail_domain::{Change, MailboxRef};
use mail_store::{Store, StoreError, message, relisting as noted, remote};

use super::ingest::{Done, relayer};

/// Notes what `mailbox` holds, before the listing that replaces it starts.
pub async fn relisting(store: &Store, mailbox: &MailboxRef) -> Result<(), StoreError> {
    let mut write = store.write().await?;
    noted::begin(&mut write, mailbox).await?;
    write.commit().await?;
    Ok(())
}

/// Removes what `mailbox` held that its listing, now whole, did not name anywhere. Nothing unless
/// [`relisting`] noted something.
pub async fn relisted(
    store: &Store,
    mailbox: &MailboxRef,
    now: Timestamp,
) -> Result<(), StoreError> {
    let waits = {
        let mut read = store.read().await?;
        noted::waits(&mut read, mailbox).await?
    };
    if !waits {
        return Ok(());
    }
    let mut write = store.write().await?;
    let left = noted::left(&mut write, mailbox).await?;
    let mut done = Done::default();
    for stored in message::get_many(&mut write, &left).await? {
        done.record(
            Some(stored.record.thread),
            [Change::MessageDelete(stored.record.id)],
        );
    }
    remote::delete_messages(&mut write, &mailbox.account, &left, None).await?;
    relayer(&mut write, &mailbox.account, &mut done, now).await?;
    write.commit().await?;
    Ok(())
}
