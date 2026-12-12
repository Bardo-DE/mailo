//! Saved views: the table `saved_view`. Local rows, never on a server; each holds its [`View`]
//! whole and is listed in the order the person arranged.

use mail_domain::{View, ViewId};
use sqlx::Row;

use crate::codec::{self, from_json, to_json};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, account};

#[cfg(test)]
mod tests;

const LIST: &str = include_str!("../sql/view/list.sql");
const PUT: &str = include_str!("../sql/view/put.sql");
const SET_POSITION: &str = include_str!("../sql/view/set_position.sql");
const REMOVE: &str = include_str!("../sql/view/remove.sql");

/// Every view, in order. A view this build cannot read, one a newer build wrote, is left out and
/// left in its row, so the views it can read are still listed.
pub async fn list(reads: &mut impl Reads) -> Result<Vec<View>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    let mut views = Vec::with_capacity(rows.len());
    for row in &rows {
        // A row that does not read as a view is skipped on purpose; see above.
        if let Ok(view) = from_json("view", &row.try_get::<String, _>("view")?) {
            views.push(view);
        }
    }
    Ok(views)
}

/// Keeps a view, replacing the one with its id in place. A new view goes last.
pub async fn put(write: &mut Write, view: &View) -> Result<(), StoreError> {
    sqlx::query(PUT)
        .bind(codec::id_blob(view.id.as_uuid()))
        .bind(to_json("view", view)?)
        .execute(write.connection())
        .await?;
    write.touch(Areas::VIEWS);
    Ok(())
}

/// Puts the views in the order given, positions 1, 2, ... A view not named keeps its position.
/// [`StoreError::NotFound`] when one named is not a view; the caller drops its write then.
pub async fn reorder(write: &mut Write, order: &[ViewId]) -> Result<(), StoreError> {
    for (id, position) in order.iter().zip(1_i64..) {
        let done = sqlx::query(SET_POSITION)
            .bind(position)
            .bind(codec::id_blob(id.as_uuid()))
            .execute(write.connection())
            .await?;
        account::changed(done, "view")?;
    }
    write.touch(Areas::VIEWS);
    Ok(())
}

/// Removes a view. [`StoreError::NotFound`] when there is none.
pub async fn remove(write: &mut Write, id: ViewId) -> Result<(), StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    account::changed(done, "view")?;
    write.touch(Areas::VIEWS);
    Ok(())
}
