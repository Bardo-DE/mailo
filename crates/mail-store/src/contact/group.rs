//! Contact groups: a name for several people at once, which the composer expands into its
//! members. A group is a vCard `KIND:group` and its members are that card's `MEMBER` URIs, kept
//! as written (a `mailto:`, a `urn:uuid:` naming another card, anything else a server put there):
//! who a URI names is decided when the group is used, so a member that names nobody here is kept.

use std::collections::BTreeMap;

use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};

use super::{BATCH, Home};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const LIST: &str = include_str!("../../sql/contact/group_list.sql");
const GET: &str = include_str!("../../sql/contact/group_get.sql");
const MEMBERS_ALL: &str = include_str!("../../sql/contact/group_members_all.sql");
const MEMBERS: &str = include_str!("../../sql/contact/group_members.sql");
const UPSERT: &str = include_str!("../../sql/contact/group_upsert.sql");
const MEMBERS_DELETE: &str = include_str!("../../sql/contact/group_members_delete.sql");
const REMOVE: &str = include_str!("../../sql/contact/group_remove.sql");

/// What a group is known by: a synced group by its card's URL, one made or imported here by
/// `local:` and its `UID`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub String);

impl GroupId {
    /// The id of a group made here whose card's `UID` is `uid`.
    pub fn local(uid: &str) -> Self {
        Self(format!("local:{uid}"))
    }
}

impl std::fmt::Display for GroupId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: GroupId,
    /// The card's `UID`, which another group's `MEMBER` may name it by. `None` only for a synced
    /// card that has none.
    pub uid: Option<String>,
    /// What the user calls it, and what typing in To finds it by.
    pub name: String,
    /// `MEMBER` URIs, in order. Empty is a group with nobody in it yet, which is valid.
    pub members: Vec<String>,
    /// The group's card as its text is kept: a made one as vCard 4.0, a synced one as the
    /// server sent it, whatever its version, with the properties nothing here reads. Empty for a
    /// group not yet written as a card.
    pub vcard: String,
    /// A synced group's etag, compared with the server's to tell whether it changed and sent as
    /// `If-Match` to write it.
    pub etag: Option<String>,
    pub home: Home,
}

/// Every group, by name without regard to ASCII case, then by id.
pub async fn groups(reads: &mut impl Reads) -> Result<Vec<Group>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    let members = sqlx::query(MEMBERS_ALL)
        .fetch_all(reads.connection())
        .await?;
    let mut by_group: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in &members {
        by_group
            .entry(row.try_get("card_group")?)
            .or_default()
            .push(row.try_get("member")?);
    }
    rows.iter()
        .map(|row| {
            let mut group = group_of_row(row)?;
            // A group with no member rows has nobody in it.
            group.members = by_group.remove(&group.id.0).unwrap_or_default();
            Ok::<_, StoreError>(group)
        })
        .collect()
}

/// The group with this id, if there is one.
pub async fn group(reads: &mut impl Reads, id: &GroupId) -> Result<Option<Group>, StoreError> {
    let stored = sqlx::query(GET)
        .bind(&id.0)
        .fetch_optional(reads.connection())
        .await?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let mut group = group_of_row(&stored)?;
    let rows = sqlx::query(MEMBERS)
        .bind(&group.id.0)
        .fetch_all(reads.connection())
        .await?;
    group.members = rows
        .iter()
        .map(|row| row.try_get("member").map_err(StoreError::from))
        .collect::<Result<_, _>>()?;
    Ok(Some(group))
}

/// Adds a group, or replaces the one with its id, members and all. [`StoreError::Conflict`] when
/// its address book does not exist.
pub async fn put_group(write: &mut Write, group: &Group) -> Result<(), StoreError> {
    let (book, href, edit) = group.home.columns();
    sqlx::query(UPSERT)
        .bind(&group.id.0)
        .bind(book)
        .bind(href)
        .bind(&group.uid)
        .bind(&group.etag)
        .bind(&group.name)
        .bind(&group.vcard)
        .bind(edit)
        .execute(write.connection())
        .await?;
    sqlx::query(MEMBERS_DELETE)
        .bind(&group.id.0)
        .execute(write.connection())
        .await?;
    let numbered: Vec<(i64, &String)> = (0_i64..).zip(&group.members).collect();
    for chunk in numbered.chunks(BATCH) {
        let mut insert = QueryBuilder::<Sqlite>::new(
            "INSERT INTO card_group_member (card_group, position, member) ",
        );
        insert.push_values(chunk, |mut values, (position, member)| {
            values
                .push_bind(&group.id.0)
                .push_bind(*position)
                .push_bind(*member);
        });
        insert.build().execute(write.connection()).await?;
    }
    write.touch(Areas::CONTACTS);
    Ok(())
}

/// Forgets a group; its members stay in the book. Whether there was one.
pub async fn remove_group(write: &mut Write, id: &GroupId) -> Result<bool, StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(&id.0)
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::CONTACTS);
    Ok(true)
}

/// A group without its members.
fn group_of_row(row: &SqliteRow) -> Result<Group, StoreError> {
    Ok(Group {
        id: GroupId(row.try_get("id")?),
        uid: row.try_get("uid")?,
        name: row.try_get("name")?,
        members: Vec::new(),
        vcard: row.try_get("vcard")?,
        etag: row.try_get("etag")?,
        home: Home::from_columns(
            "group",
            row.try_get("book")?,
            row.try_get("href")?,
            row.try_get("edit")?,
        )?,
    })
}
