//! Labels: the table `label`, flat, made by the user or mirrored from the provider.

use std::collections::HashMap;

use mail_domain::{
    AccountId, Hue, Label, LabelId, LabelOrigin, MessageId, ServerLabels, ThreadId, label_keyword,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, account};

#[cfg(test)]
mod tests;

const LIST: &str = include_str!("../sql/label/list.sql");
const GET: &str = include_str!("../sql/label/get.sql");
const BY_NAME: &str = include_str!("../sql/label/by_name.sql");
const INSERT: &str = include_str!("../sql/label/insert.sql");
const RENAME: &str = include_str!("../sql/label/rename.sql");
const SET_HUE: &str = include_str!("../sql/label/set_hue.sql");
const MESSAGES: &str = include_str!("../sql/label/messages.sql");
const NAMES: &str = include_str!("../sql/label/names.sql");
const THREADS_OF: &str = include_str!("../sql/label/threads_of.sql");
const REMOVE: &str = include_str!("../sql/label/remove.sql");

/// The account's labels, by name.
pub async fn list(reads: &mut impl Reads, account: &AccountId) -> Result<Vec<Label>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(label_of).collect()
}

/// The label with this id, if there is one.
pub async fn get(reads: &mut impl Reads, id: LabelId) -> Result<Option<Label>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(label_of).transpose()
}

/// The messages that carry this label, by id: what a folder of the label lists.
pub async fn messages(reads: &mut impl Reads, id: LabelId) -> Result<Vec<MessageId>, StoreError> {
    let rows = sqlx::query(MESSAGES)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| crate::message::message_id(&row.try_get::<Vec<u8>, _>("message")?))
        .collect()
}

/// The conversations with a message that carries this label.
pub async fn threads(reads: &mut impl Reads, id: LabelId) -> Result<Vec<ThreadId>, StoreError> {
    let rows = sqlx::query(THREADS_OF)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            codec::id_from(&row.try_get::<Vec<u8>, _>("thread")?)
                .map(ThreadId::from_uuid)
                .map_err(unreadable("thread label"))
        })
        .collect()
}

/// The names of those of `ids` that are labels of `account`, by id: what the server is told a
/// label is. An id that names no label of the account has no entry.
pub(crate) async fn names(
    reads: &mut impl Reads,
    account: &AccountId,
    ids: &[LabelId],
) -> Result<HashMap<LabelId, String>, StoreError> {
    let mut query = QueryBuilder::<Sqlite>::new(NAMES);
    query
        .push_bind(account.as_str().to_owned())
        .push(" AND id IN (");
    let mut list = query.separated(", ");
    for id in ids {
        list.push_bind(codec::id_blob(id.as_uuid()));
    }
    list.push_unseparated(")");
    let rows = query.build().fetch_all(reads.connection()).await?;
    rows.iter()
        .map(|row| {
            Ok((
                LabelId::from_uuid(
                    codec::id_from(&row.try_get::<Vec<u8>, _>("id")?)
                        .map_err(unreadable("label"))?,
                ),
                row.try_get("name")?,
            ))
        })
        .collect()
}

/// The label of `account` with this name, if there is one.
pub async fn by_name(
    reads: &mut impl Reads,
    account: &AccountId,
    name: &str,
) -> Result<Option<Label>, StoreError> {
    let row = sqlx::query(BY_NAME)
        .bind(account.as_str())
        .bind(name)
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(label_of).transpose()
}

/// Writes a new label. [`StoreError::Conflict`] when the account already has one by that name,
/// the id is taken, or there is no such account.
pub async fn insert(write: &mut Write, label: &Label) -> Result<(), StoreError> {
    sqlx::query(INSERT)
        .bind(codec::id_blob(label.id.as_uuid()))
        .bind(label.account.as_str())
        .bind(&label.name)
        .bind(label.color.map(Word::word))
        .bind(label.origin.word())
        .execute(write.connection())
        .await?;
    write.touch(Areas::LABELS);
    Ok(())
}

/// A label the user names, on `account`. [`StoreError::Conflict`] when the account already has
/// one by that name; and, on an account that keeps its labels on the server as keywords, when
/// another label's name makes the same keyword (`Project X` and `Project_X`), which the server
/// would take for one.
pub async fn create(
    write: &mut Write,
    account: &AccountId,
    name: &str,
) -> Result<LabelId, StoreError> {
    let keywords = account::caps(write, account)
        .await?
        .is_some_and(|caps| caps.labels == ServerLabels::Keywords);
    if keywords && makes_a_keyword_already_made(name, &list(write, account).await?) {
        return Err(StoreError::Conflict {
            why: format!("{name:?} makes the same keyword as another label"),
        });
    }
    let label = Label {
        id: LabelId::generate(),
        account: account.clone(),
        name: name.to_owned(),
        color: None,
        origin: LabelOrigin::User,
    };
    insert(write, &label).await?;
    Ok(label.id)
}

/// Renames a label. [`StoreError::NotFound`] when there is none; [`StoreError::Conflict`] when
/// the account has another by that name.
pub async fn rename(write: &mut Write, id: LabelId, name: &str) -> Result<(), StoreError> {
    let done = sqlx::query(RENAME)
        .bind(name)
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    account::changed(done, "label")?;
    write.touch(Areas::LABELS);
    Ok(())
}

/// Gives a label a colour, or lets the UI choose again with `None`. [`StoreError::NotFound`] when
/// there is no such label.
pub async fn set_hue(write: &mut Write, id: LabelId, hue: Option<Hue>) -> Result<(), StoreError> {
    let done = sqlx::query(SET_HUE)
        .bind(hue.map(Word::word))
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    account::changed(done, "label")?;
    write.touch(Areas::LABELS);
    Ok(())
}

/// Removes a label, which goes from every message and thread that had it. Whether there was one.
pub async fn remove(write: &mut Write, id: LabelId) -> Result<bool, StoreError> {
    let blob = codec::id_blob(id.as_uuid());
    let threads = sqlx::query(THREADS_OF)
        .bind(&blob)
        .fetch_all(write.connection())
        .await?;
    let done = sqlx::query(REMOVE)
        .bind(&blob)
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::LABELS);
    for row in &threads {
        let thread = codec::id_from(&row.try_get::<Vec<u8>, _>("thread")?)
            .map_err(unreadable("thread label"))?;
        write.touch_thread(ThreadId::from_uuid(thread));
    }
    Ok(true)
}

/// Whether `name` makes a keyword that another of `labels` already makes, compared as IMAP
/// compares keywords. A pure decision, to move to `mail_logic` with the rest of the label policy.
fn makes_a_keyword_already_made(name: &str, labels: &[Label]) -> bool {
    label_keyword(name).is_some_and(|keyword| {
        labels.iter().any(|label| {
            label_keyword(&label.name).is_some_and(|held| held.eq_ignore_ascii_case(&keyword))
        })
    })
}

fn label_of(row: &SqliteRow) -> Result<Label, StoreError> {
    let what = "label";
    Ok(Label {
        id: LabelId::from_uuid(
            codec::id_from(&row.try_get::<Vec<u8>, _>("id")?).map_err(unreadable(what))?,
        ),
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(what))?,
        name: row.try_get("name")?,
        color: row
            .try_get::<Option<String>, _>("hue")?
            .map(|word| Hue::from_word(&word))
            .transpose()
            .map_err(unreadable("label hue"))?,
        origin: LabelOrigin::from_word(&row.try_get::<String, _>("origin")?)
            .map_err(unreadable("label origin"))?,
    })
}
