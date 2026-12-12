//! Messages that could not be parsed, by the time they were last tried: what a pass leaves alone
//! until it is worth trying again.

use jiff::Timestamp;
use mail_domain::{AccountId, MailboxRef, RemoteRef};

use crate::codec;
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

const SINCE: &str = include_str!("../../sql/remote/unreadable_since.sql");

/// The addresses in `mailbox` that were tried at `since` or later and could not be read.
pub async fn since(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
    since: Timestamp,
) -> Result<Vec<RemoteRef>, StoreError> {
    let rows = sqlx::query(SINCE)
        .bind(mailbox.account.as_str())
        .bind(&mailbox.path)
        .bind(codec::millis(since))
        .fetch_all(reads.connection())
        .await?;
    super::remotes_of(&rows)
}

/// Records that `remotes` could not be read when tried at `at`, replacing an earlier try.
/// [`StoreError::NotFound`] when a folder is not stored, and then nothing is recorded.
pub async fn mark(
    write: &mut Write,
    account: &AccountId,
    remotes: &[RemoteRef],
    at: Timestamp,
) -> Result<(), StoreError> {
    let mut keys = Vec::with_capacity(remotes.len());
    for remote in remotes {
        keys.push(super::key_for_write(write, account, remote).await?);
    }
    for key in &keys {
        key.bind(sqlx::query(key.statements().mark_unreadable))
            .bind(codec::millis(at))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}
