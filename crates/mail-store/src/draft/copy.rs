//! The links between drafts and their copies in a server's Drafts folder
//! ([`mail_logic::draft_copy`] says what is done about them). A link outlives its draft, until the
//! copy is known to be gone from the server.

use mail_domain::{AccountId, BlobHash, DraftId, RemoteRef};
use mail_logic::draft_copy::{CopyId, Wanted};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, DecodeError, from_json, to_json, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const ADD: &str = include_str!("../../sql/draft/copy_add.sql");
const PLACE: &str = include_str!("../../sql/draft/copy_place.sql");
const UNWANT: &str = include_str!("../../sql/draft/copy_unwant.sql");
const UNWANT_ONE: &str = include_str!("../../sql/draft/copy_unwant_one.sql");
const FORGET: &str = include_str!("../../sql/draft/copy_forget.sql");
const DOUBT: &str = include_str!("../../sql/draft/copy_doubt.sql");
const DOUBT_ONE: &str = include_str!("../../sql/draft/copy_doubt_one.sql");
const DOUBTED: &str = include_str!("../../sql/draft/copy_doubted.sql");
const LIST: &str = include_str!("../../sql/draft/copy_list.sql");
const OF: &str = include_str!("../../sql/draft/copy_of.sql");

const WHAT: &str = "draft copy";

/// Where a copy is on its server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub remote: RemoteRef,
    /// Which writing of it, on a server that changes a draft in place.
    pub version: Option<String>,
}

/// A copy of a draft, as a link to it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftCopy {
    pub account: AccountId,
    pub draft: DraftId,
    /// `None` until the server has said where it put it.
    pub place: Option<Place>,
    /// The `Message-ID` it carries, without angle brackets.
    pub message_id: String,
    /// The hash of the bytes put up from here; `None` for a copy another device wrote.
    pub put: Option<BlobHash>,
    /// The hash of what the draft said when the two last agreed.
    pub agreed: BlobHash,
    pub wanted: Wanted,
}

/// Links a draft to a copy of it. [`StoreError::Conflict`] when its account is not stored.
pub async fn link(write: &mut Write, copy: &DraftCopy) -> Result<CopyId, StoreError> {
    let (remote, version) = columns_of(copy.place.as_ref())?;
    let done = sqlx::query(ADD)
        .bind(copy.account.as_str())
        .bind(codec::id_blob(copy.draft.as_uuid()))
        .bind(remote)
        .bind(version)
        .bind(&copy.message_id)
        .bind(copy.put.as_ref().map(codec::hash_blob))
        .bind(codec::hash_blob(&copy.agreed))
        .bind(match copy.wanted {
            Wanted::Kept => "kept",
            Wanted::Removed => "removed",
        })
        .execute(write.connection())
        .await?;
    write.touch(Areas::DRAFT_COPIES);
    Ok(CopyId(done.last_insert_rowid()))
}

/// Says where a copy is, once its server has. Whether there was such a link.
pub async fn place(write: &mut Write, id: CopyId, place: &Place) -> Result<bool, StoreError> {
    let (remote, version) = columns_of(Some(place))?;
    let done = sqlx::query(PLACE)
        .bind(remote)
        .bind(version)
        .bind(id.0)
        .execute(write.connection())
        .await?;
    Ok(touched(write, done.rows_affected()) > 0)
}

/// Says the links moved, when `rows` of them did.
fn touched(write: &mut Write, rows: u64) -> u64 {
    if rows > 0 {
        write.touch(Areas::DRAFT_COPIES);
    }
    rows
}

/// Marks every copy of `draft` as one to remove, but `keep`: the one that takes their place, or
/// none when the draft was sent or discarded. How many were wanted until now.
pub async fn unwant(
    write: &mut Write,
    draft: DraftId,
    keep: Option<CopyId>,
) -> Result<u64, StoreError> {
    let done = sqlx::query(UNWANT)
        .bind(codec::id_blob(draft.as_uuid()))
        .bind(keep.map(|id| id.0))
        .execute(write.connection())
        .await?;
    Ok(touched(write, done.rows_affected()))
}

/// Marks one copy as one to remove.
pub async fn unwant_one(write: &mut Write, id: CopyId) -> Result<(), StoreError> {
    let done = sqlx::query(UNWANT_ONE)
        .bind(id.0)
        .execute(write.connection())
        .await?;
    touched(write, done.rows_affected());
    Ok(())
}

/// Marks every link of `account` whose copy is wanted: one that nothing ties to a draft was left
/// on the server unread, and may be what became of any of theirs.
pub async fn doubt(write: &mut Write, account: &AccountId) -> Result<(), StoreError> {
    sqlx::query(DOUBT)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    Ok(())
}

/// Whether [`doubt`] marked this link.
pub async fn doubted(reads: &mut impl Reads, id: CopyId) -> Result<bool, StoreError> {
    let marked: Option<bool> = sqlx::query_scalar(DOUBTED)
        .bind(id.0)
        .fetch_optional(reads.connection())
        .await?;
    Ok(marked == Some(true))
}

/// Puts the link `copy` in the place of `old`, with the mark [`doubt`] left on that one.
pub async fn relink(
    write: &mut Write,
    old: CopyId,
    copy: &DraftCopy,
) -> Result<CopyId, StoreError> {
    let new = link(write, copy).await?;
    if doubted(write, old).await? {
        sqlx::query(DOUBT_ONE)
            .bind(new.0)
            .execute(write.connection())
            .await?;
    }
    unlink(write, old).await?;
    Ok(new)
}

/// Forgets a link: its copy is gone, or another holds its place. Whether there was one.
pub async fn unlink(write: &mut Write, id: CopyId) -> Result<bool, StoreError> {
    let done = sqlx::query(FORGET)
        .bind(id.0)
        .execute(write.connection())
        .await?;
    Ok(touched(write, done.rows_affected()) > 0)
}

/// The links of an account, the oldest first.
pub async fn links(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<(CopyId, DraftCopy)>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(copy_of).collect()
}

/// The links of a draft, the oldest first.
pub async fn links_of(
    reads: &mut impl Reads,
    draft: DraftId,
) -> Result<Vec<(CopyId, DraftCopy)>, StoreError> {
    let rows = sqlx::query(OF)
        .bind(codec::id_blob(draft.as_uuid()))
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(copy_of).collect()
}

fn columns_of(place: Option<&Place>) -> Result<(Option<String>, Option<&str>), StoreError> {
    let Some(place) = place else {
        return Ok((None, None));
    };
    Ok((
        Some(to_json(WHAT, &place.remote)?),
        place.version.as_deref(),
    ))
}

fn copy_of(row: &SqliteRow) -> Result<(CopyId, DraftCopy), StoreError> {
    let version = row.try_get("version")?;
    let place = row
        .try_get::<Option<String>, _>("remote")?
        .map(|text| from_json(WHAT, &text))
        .transpose()?
        .map(|remote| Place { remote, version });
    let hash = |bytes: Vec<u8>| codec::hash_from(&bytes).map_err(unreadable(WHAT));
    let wanted = row.try_get::<String, _>("wanted")?;
    let copy = DraftCopy {
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(WHAT))?,
        draft: DraftId::from_uuid(
            codec::id_from(&row.try_get::<Vec<u8>, _>("draft")?).map_err(unreadable(WHAT))?,
        ),
        place,
        message_id: row.try_get("message_id")?,
        put: row
            .try_get::<Option<Vec<u8>>, _>("put")?
            .map(hash)
            .transpose()?,
        agreed: hash(row.try_get("agreed")?)?,
        wanted: match wanted.as_str() {
            "kept" => Wanted::Kept,
            "removed" => Wanted::Removed,
            _ => {
                return Err(unreadable(WHAT)(DecodeError::Word {
                    kind: "whether a copy is wanted",
                    word: wanted,
                }));
            }
        },
    };
    Ok((CopyId(row.try_get("id")?), copy))
}
