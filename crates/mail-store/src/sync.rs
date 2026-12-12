//! How far each folder has been synced: the table `sync_state`, one row per folder, and one for
//! the whole account where the protocol syncs an account (JMAP, under [`JMAP_ALL`]).
//!
//! The cursor and `held_through` are the protocol's own, kept whole and never looked into. A row
//! is made by [`put_cursor`]; the marks that follow it (`held_through` and when each sweep last
//! finished) are written only to a row that exists, and survive every later cursor.

use jiff::Timestamp;
use mail_domain::{AccountId, JMAP_ALL, MailboxRef, SyncCursor};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write, folder};

#[cfg(test)]
mod tests;

const GET_FOLDER: &str = include_str!("../sql/sync/get_folder.sql");
const GET_ACCOUNT: &str = include_str!("../sql/sync/get_account.sql");
const PUT_FOLDER: &str = include_str!("../sql/sync/put_folder.sql");
const PUT_ACCOUNT: &str = include_str!("../sql/sync/put_account.sql");
const MARK_FOLDER: &str = include_str!("../sql/sync/mark_folder.sql");
const MARK_ACCOUNT: &str = include_str!("../sql/sync/mark_account.sql");
const FORGET_FOLDER: &str = include_str!("../sql/sync/forget_folder.sql");
const FORGET_ACCOUNT: &str = include_str!("../sql/sync/forget_account.sql");
const LAST_SYNCED: &str = include_str!("../sql/sync/last_synced.sql");

/// How long a cursor that has not moved is left as it was written. `synced_at` is read as
/// progress, so a pass that finds nothing new still says it ran, but once a minute does that as
/// well as once a pass.
const REWRITE_AFTER_MS: i64 = 60_000;

/// When each scheduled sweep of one folder last finished. `None` for one that has not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    /// The last time every flag was brought up to date.
    pub flags: Option<Timestamp>,
    /// The last time what the server had deleted was found.
    pub expunges: Option<Timestamp>,
}

/// What is kept of how far a folder has been synced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// Where the last sync got to.
    pub cursor: SyncCursor,
    /// The cursor the folder's held messages are complete through, where that differs.
    pub held_through: Option<SyncCursor>,
    /// When the cursor was last written.
    pub synced_at: Timestamp,
    pub swept: Swept,
}

/// The folder a mailbox is the state of: a row id, or the whole account.
#[derive(Debug, Clone, Copy)]
enum Scope {
    Folder(i64),
    Account,
}

async fn scope_of(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
) -> Result<Option<Scope>, StoreError> {
    if mailbox.path == JMAP_ALL {
        return Ok(Some(Scope::Account));
    }
    Ok(folder::id_of(reads, &mailbox.account, &mailbox.path)
        .await?
        .map(Scope::Folder))
}

/// What is kept of `mailbox`'s sync, if it has a cursor.
pub async fn state(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
) -> Result<Option<State>, StoreError> {
    let Some(scope) = scope_of(reads, mailbox).await? else {
        return Ok(None);
    };
    let row = match scope {
        Scope::Folder(folder) => {
            sqlx::query(GET_FOLDER)
                .bind(mailbox.account.as_str())
                .bind(folder)
                .fetch_optional(reads.connection())
                .await?
        }
        Scope::Account => {
            sqlx::query(GET_ACCOUNT)
                .bind(mailbox.account.as_str())
                .fetch_optional(reads.connection())
                .await?
        }
    };
    row.as_ref().map(state_of).transpose()
}

/// Where the sync of `mailbox` got to, if it has.
pub async fn cursor(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
) -> Result<Option<SyncCursor>, StoreError> {
    Ok(state(reads, mailbox).await?.map(|state| state.cursor))
}

/// The cursor the held messages of `mailbox` are complete through, if one was marked.
pub async fn held_through(
    reads: &mut impl Reads,
    mailbox: &MailboxRef,
) -> Result<Option<SyncCursor>, StoreError> {
    Ok(state(reads, mailbox)
        .await?
        .and_then(|state| state.held_through))
}

/// When each sweep of `mailbox` last finished; none for a folder with no cursor yet.
pub async fn swept(reads: &mut impl Reads, mailbox: &MailboxRef) -> Result<Swept, StoreError> {
    Ok(state(reads, mailbox)
        .await?
        .map_or_else(Swept::default, |state| state.swept))
}

/// When the last pass of `account` finished, as the newest stamp of its folders.
pub async fn last_synced(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Option<Timestamp>, StoreError> {
    let stamp = sqlx::query_scalar::<_, Option<i64>>(LAST_SYNCED)
        .bind(account.as_str())
        .fetch_one(reads.connection())
        .await?;
    codec::instant_opt(stamp).map_err(unreadable("sync_state.synced_at"))
}

/// Writes where the sync of `mailbox` got to, at `now`. A cursor that has not moved is left as
/// it was for a minute, so that a pass that found nothing is not a write. The other marks of the
/// row stay. [`StoreError::NotFound`] when the folder is not stored.
pub async fn put_cursor(
    write: &mut Write,
    mailbox: &MailboxRef,
    cursor: &SyncCursor,
    now: Timestamp,
) -> Result<(), StoreError> {
    let scope = scope_of(write, mailbox)
        .await?
        .ok_or(StoreError::NotFound { what: "folder" })?;
    let cursor = codec::to_json("sync cursor", cursor)?;
    let stale = codec::millis(now).saturating_sub(REWRITE_AFTER_MS);
    let written = match scope {
        Scope::Folder(folder) => {
            sqlx::query(PUT_FOLDER)
                .bind(mailbox.account.as_str())
                .bind(folder)
                .bind(cursor)
                .bind(codec::millis(now))
                .bind(stale)
                .execute(write.connection())
                .await?
        }
        Scope::Account => {
            sqlx::query(PUT_ACCOUNT)
                .bind(mailbox.account.as_str())
                .bind(cursor)
                .bind(codec::millis(now))
                .bind(stale)
                .execute(write.connection())
                .await?
        }
    };
    if written.rows_affected() > 0 {
        write.touch_account(mailbox.account.clone());
    }
    Ok(())
}

/// Marks that every flag of `mailbox` was brought up to date at `at`. Nothing, for a folder with
/// no cursor yet.
pub async fn mark_flags_swept(
    write: &mut Write,
    mailbox: &MailboxRef,
    at: Timestamp,
) -> Result<(), StoreError> {
    mark(write, mailbox, Some(at), None, None).await
}

/// Marks that what the server had deleted from `mailbox` was found at `at`. Nothing, for a folder
/// with no cursor yet.
pub async fn mark_expunges_swept(
    write: &mut Write,
    mailbox: &MailboxRef,
    at: Timestamp,
) -> Result<(), StoreError> {
    mark(write, mailbox, None, Some(at), None).await
}

/// Marks the held messages of `mailbox` complete through `through`. Nothing, for a folder with no
/// cursor yet.
pub async fn mark_held_through(
    write: &mut Write,
    mailbox: &MailboxRef,
    through: &SyncCursor,
) -> Result<(), StoreError> {
    let through = codec::to_json("sync cursor", through)?;
    mark(write, mailbox, None, None, Some(through)).await
}

async fn mark(
    write: &mut Write,
    mailbox: &MailboxRef,
    flags: Option<Timestamp>,
    expunges: Option<Timestamp>,
    held_through: Option<String>,
) -> Result<(), StoreError> {
    let Some(scope) = scope_of(write, mailbox).await? else {
        return Ok(());
    };
    let (flags, expunges) = (flags.map(codec::millis), expunges.map(codec::millis));
    match scope {
        Scope::Folder(folder) => {
            sqlx::query(MARK_FOLDER)
                .bind(mailbox.account.as_str())
                .bind(folder)
                .bind(flags)
                .bind(expunges)
                .bind(held_through)
                .execute(write.connection())
                .await?;
        }
        Scope::Account => {
            sqlx::query(MARK_ACCOUNT)
                .bind(mailbox.account.as_str())
                .bind(flags)
                .bind(expunges)
                .bind(held_through)
                .execute(write.connection())
                .await?;
        }
    }
    Ok(())
}

/// Drops what is kept of `mailbox`'s sync: the next sync starts it over.
pub async fn forget(write: &mut Write, mailbox: &MailboxRef) -> Result<(), StoreError> {
    let Some(scope) = scope_of(write, mailbox).await? else {
        return Ok(());
    };
    let done = match scope {
        Scope::Folder(folder) => {
            sqlx::query(FORGET_FOLDER)
                .bind(mailbox.account.as_str())
                .bind(folder)
                .execute(write.connection())
                .await?
        }
        Scope::Account => {
            sqlx::query(FORGET_ACCOUNT)
                .bind(mailbox.account.as_str())
                .execute(write.connection())
                .await?
        }
    };
    if done.rows_affected() > 0 {
        write.touch_account(mailbox.account.clone());
    }
    Ok(())
}

fn state_of(row: &SqliteRow) -> Result<State, StoreError> {
    Ok(State {
        cursor: codec::from_json("sync cursor", &row.try_get::<String, _>("cursor")?)?,
        held_through: row
            .try_get::<Option<String>, _>("held_through")?
            .map(|text| codec::from_json("sync cursor", &text))
            .transpose()?,
        synced_at: codec::instant_from(row.try_get("synced_at")?)
            .map_err(unreadable("sync_state.synced_at"))?,
        swept: Swept {
            flags: codec::instant_opt(row.try_get("flags_swept_at")?)
                .map_err(unreadable("sync_state.flags_swept_at"))?,
            expunges: codec::instant_opt(row.try_get("expunges_swept_at")?)
                .map_err(unreadable("sync_state.expunges_swept_at"))?,
        },
    })
}
