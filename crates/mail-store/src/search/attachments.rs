//! The words inside attached files: which parts are still to be read, what was read of them, and
//! which of a search's results were found there.
//!
//! The index `attachment_fts` is contentless and keyed by `attachment_text.id`, and no trigger
//! writes it: whatever deletes a part calls [`forget`] first. Reading a part is two writes, one
//! as it is [begun](begin) and one as it [ends](finish), so a file that takes the process down
//! with it is tried twice and then left.

use std::collections::BTreeMap;

use mail_domain::filter::search_tokens;
use mail_domain::{BlobHash, Filter, MessageId, ThreadId};
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::codec::{self, unreadable};
use crate::in_list;
use crate::message::Content;
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

const UNREAD: &str = include_str!("../../sql/search/attachments_unread.sql");
const BEGIN: &str = include_str!("../../sql/search/attachment_begin.sql");
const DONE: &str = include_str!("../../sql/search/attachment_done.sql");
const UNINDEX: &str = include_str!("../../sql/search/attachment_unindex.sql");
const INDEX: &str = include_str!("../../sql/search/attachment_index.sql");
const FORGET: &str = include_str!("../../sql/search/attachment_forget.sql");
const FORGET_ACCOUNT: &str = include_str!("../../sql/search/attachment_forget_account.sql");

/// A part whose bytes are held here and whose words have not been read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    pub message: MessageId,
    /// Its place among the message's parts.
    pub position: u32,
    pub name: Option<String>,
    pub mime: String,
    /// Its bytes, decoded.
    pub size: u64,
    /// [`Content::Held`] or [`Content::InRaw`]: one left on the server is not listed.
    pub content: Content,
    /// The message's own bytes, which an [`Content::InRaw`] part is inside.
    pub raw: Option<BlobHash>,
}

/// At most `limit` parts to read, those of the newest messages first.
pub async fn unread(reads: &mut impl Reads, limit: u32) -> Result<Vec<Unread>, StoreError> {
    let rows = sqlx::query(UNREAD)
        .bind(i64::from(limit))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            let hash = |column: &str| -> Result<Option<BlobHash>, StoreError> {
                row.try_get::<Option<Vec<u8>>, _>(column)?
                    .map(|bytes| codec::hash_from(&bytes).map_err(unreadable("part blob")))
                    .transpose()
            };
            let number = |column: &str| -> Result<u32, StoreError> {
                let stored: i64 = row.try_get(column)?;
                u32::try_from(stored).map_err(|_| {
                    unreadable("attachment")(codec::DecodeError::Word {
                        kind: "part number",
                        word: stored.to_string(),
                    })
                })
            };
            let content = match hash("blob")? {
                Some(blob) => Content::Held(blob),
                None => Content::InRaw(number("part_in_raw")?),
            };
            Ok(Unread {
                message: crate::message::message_id(&row.try_get::<Vec<u8>, _>("message")?)?,
                position: number("position")?,
                name: row.try_get("name")?,
                mime: row.try_get("mime")?,
                size: codec::count_of(row.try_get("size")?).map_err(unreadable("part size"))?,
                content,
                raw: hash("raw")?,
            })
        })
        .collect()
}

/// Records that the reading of a part is beginning. Nothing for a part no longer held.
pub async fn begin(write: &mut Write, part: &Unread) -> Result<(), StoreError> {
    sqlx::query(BEGIN)
        .bind(codec::id_blob(part.message.as_uuid()))
        .bind(i64::from(part.position))
        .execute(write.connection())
        .await?;
    Ok(())
}

/// Records that a part has been dealt with, and indexes `text` where there is any: `None` for a
/// file whose words are not read. Nothing for a part erased or rewritten since it was
/// [begun](begin).
pub async fn finish(
    write: &mut Write,
    part: &Unread,
    text: Option<&str>,
) -> Result<(), StoreError> {
    let id: Option<i64> = sqlx::query_scalar(DONE)
        .bind(codec::id_blob(part.message.as_uuid()))
        .bind(i64::from(part.position))
        .fetch_optional(write.connection())
        .await?;
    let Some(id) = id else {
        return Ok(());
    };
    sqlx::query(UNINDEX)
        .bind(id)
        .execute(write.connection())
        .await?;
    let words = text.map(search_tokens).filter(|words| !words.is_empty());
    if let Some(words) = words {
        sqlx::query(INDEX)
            .bind(id)
            .bind(words.join(" "))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// Drops the words of these messages' parts. Called while the parts are still held.
pub(super) async fn forget(write: &mut Write, ids: &[MessageId]) -> Result<(), StoreError> {
    for id in ids {
        sqlx::query(FORGET)
            .bind(codec::id_blob(id.as_uuid()))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// [`forget`] for every message of an account.
pub(super) async fn forget_account(
    write: &mut Write,
    account: &mail_domain::AccountId,
) -> Result<(), StoreError> {
    sqlx::query(FORGET_ACCOUNT)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    Ok(())
}

/// The `MATCH` argument of each thing `filter` wants said: a word or phrase, or, for the
/// spellings a word still being typed may stand for, any one of them.
fn wanted(filter: &Filter, negated: bool, out: &mut Vec<String>) {
    match filter {
        Filter::Or(children)
            if !negated && children.iter().all(|c| matches!(c, Filter::Text(_))) =>
        {
            let mut any = Vec::new();
            for child in children {
                wanted(child, negated, &mut any);
            }
            if !any.is_empty() {
                out.push(any.join(" OR "));
            }
        }
        Filter::And(children) | Filter::Or(children) => {
            for child in children {
                wanted(child, negated, out);
            }
        }
        Filter::Not(inner) => wanted(inner, !negated, out),
        Filter::Text(clause) if !negated => out.extend(super::match_args(clause)),
        _ => {}
    }
}

/// The threads of `window` that a word of `filter` was found for in an attached file and in none
/// of their messages, each with that file's name.
pub async fn found_in(
    reads: &mut impl Reads,
    filter: &Filter,
    window: &[ThreadId],
) -> Result<BTreeMap<ThreadId, String>, StoreError> {
    let mut found = BTreeMap::new();
    if window.is_empty() {
        return Ok(found);
    }
    let mut needles = Vec::new();
    wanted(filter, false, &mut needles);
    for needle in needles {
        let rows = in_list::rows_by(reads, window, |chunk| {
            let mut query = QueryBuilder::<Sqlite>::new(
                "SELECT x.thread AS thread, p.name AS name FROM message x \
                 JOIN attachment_text r ON r.message = x.id \
                 JOIN attachment p ON p.message = r.message AND p.position = r.position \
                 WHERE x.thread IN (",
            );
            in_list::push_keys(&mut query, chunk, ")");
            query
                .push(
                    " AND r.id IN (SELECT rowid FROM attachment_fts \
                     WHERE attachment_fts MATCH ",
                )
                .push_bind(needle.clone())
                .push(
                    ") AND x.thread NOT IN (SELECT y.thread FROM message y WHERE y.rowid IN \
                     (SELECT rowid FROM message_fts WHERE message_fts MATCH ",
                )
                .push_bind(needle.clone())
                .push(")) ORDER BY x.date DESC, r.position");
            query
        })
        .await?;
        for row in &rows {
            let thread = crate::thread::thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?;
            // A part with no name is listed by the reader under the same empty one.
            let name: Option<String> = row.try_get("name")?;
            found.entry(thread).or_insert(name.unwrap_or_default()); // no name: see above
        }
    }
    Ok(found)
}
