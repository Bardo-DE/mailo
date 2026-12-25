//! What a fetch of the server's Drafts folder leaves behind: which draft took another's place,
//! and which copies could not be read.

use mail_domain::{AccountId, BlobHash, DraftId, RemoteRef, RfcMessageId};
use sqlx::Row;

use crate::codec::{self, from_json, to_json, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const SUCCESSOR_SET: &str = include_str!("../../sql/draft/successor_set.sql");
const SUCCESSOR_GET: &str = include_str!("../../sql/draft/successor_get.sql");
const REFUSED_SET: &str = include_str!("../../sql/draft/refused_set.sql");
const REFUSED_LIST: &str = include_str!("../../sql/draft/refused_list.sql");
const REFUSED_FORGET: &str = include_str!("../../sql/draft/refused_forget.sql");
const REFUSED_COUNT: &str = include_str!("../../sql/draft/refused_count.sql");

const WHAT: &str = "draft copy left on the server";

/// What a copy left on the server waits for before it is read again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waits {
    /// It is not read again: nothing that may come would change what it says.
    Nothing,
    /// The message it answers.
    Message(RfcMessageId),
    /// An identity it is from: the hash of the identities there were.
    Identities(BlobHash),
}

/// Records that `new` took the place of `old`.
pub async fn replaced(write: &mut Write, old: DraftId, new: DraftId) -> Result<(), StoreError> {
    sqlx::query(SUCCESSOR_SET)
        .bind(codec::id_blob(old.as_uuid()))
        .bind(codec::id_blob(new.as_uuid()))
        .execute(write.connection())
        .await?;
    write.touch(Areas::DRAFTS);
    Ok(())
}

/// The draft that took the place of `old`, if one did.
pub async fn successor(
    reads: &mut impl Reads,
    old: DraftId,
) -> Result<Option<DraftId>, StoreError> {
    let row = sqlx::query(SUCCESSOR_GET)
        .bind(codec::id_blob(old.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| {
        codec::id_from(&row.try_get::<Vec<u8>, _>("new")?)
            .map(DraftId::from_uuid)
            .map_err(unreadable(WHAT))
    })
    .transpose()
}

/// A copy left on the server, as it was when it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub remote: RemoteRef,
    /// Which writing of it, on a server that changes a draft in place.
    pub version: Option<String>,
    pub waits: Waits,
}

/// Records that the copy at `remote`, as `version` writes it, is left on the server, and what it
/// `waits` for.
pub async fn refuse(
    write: &mut Write,
    account: &AccountId,
    remote: &RemoteRef,
    version: Option<&str>,
    waits: &Waits,
) -> Result<(), StoreError> {
    let (message, identities) = match waits {
        Waits::Nothing => (None, None),
        Waits::Message(id) => (Some(id.as_str()), None),
        Waits::Identities(hash) => (None, Some(codec::hash_blob(hash))),
    };
    sqlx::query(REFUSED_SET)
        .bind(account.as_str())
        .bind(to_json(WHAT, remote)?)
        .bind(version)
        .bind(message)
        .bind(identities)
        .execute(write.connection())
        .await?;
    write.touch(Areas::DRAFTS);
    Ok(())
}

/// The copies of `account` left on its server.
pub async fn refused(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<Refused>, StoreError> {
    let rows = sqlx::query(REFUSED_LIST)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            let remote = from_json(WHAT, &row.try_get::<String, _>("remote")?)?;
            let message: Option<String> = row.try_get("waits_message")?;
            let identities: Option<Vec<u8>> = row.try_get("waits_identities")?;
            let waits = match (message, identities) {
                // An id that no longer parses names no message to wait for.
                (Some(id), _) => RfcMessageId::parse(&id).map_or(Waits::Nothing, Waits::Message),
                (None, Some(bytes)) => {
                    Waits::Identities(codec::hash_from(&bytes).map_err(unreadable(WHAT))?)
                }
                (None, None) => Waits::Nothing,
            };
            Ok(Refused {
                remote,
                version: row.try_get("version")?,
                waits,
            })
        })
        .collect()
}

/// Forgets a copy left on the server: it is gone from there, or was read after all.
pub async fn forget_refused(
    write: &mut Write,
    account: &AccountId,
    remote: &RemoteRef,
) -> Result<(), StoreError> {
    let done = sqlx::query(REFUSED_FORGET)
        .bind(account.as_str())
        .bind(to_json(WHAT, remote)?)
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::DRAFTS);
    }
    Ok(())
}

/// How many copies of `account` are only on its server.
pub async fn refused_count(reads: &mut impl Reads, account: &AccountId) -> Result<u64, StoreError> {
    let row = sqlx::query(REFUSED_COUNT)
        .bind(account.as_str())
        .fetch_one(reads.connection())
        .await?;
    codec::count_of(row.try_get("held")?).map_err(unreadable(WHAT))
}
