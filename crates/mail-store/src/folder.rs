//! Server folders: the table `folder`, which is the one home of a folder's role.
//!
//! A role is a folder's own column. The server's listing sets it ([`replace_listing`]) unless the
//! person picked one ([`pick_role`]), and a pick survives every listing. Everything else that
//! names a folder names its row id, so a rename here renames nothing elsewhere.

use mail_domain::folder::renamed;
use mail_domain::{AccountId, Folder, FolderRoles, MailboxRole, SpecialUse};
use mail_logic::follow::{actions_renamed, filter_moved};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, rule, view};

#[cfg(test)]
mod tests;

const LIST: &str = include_str!("../sql/folder/list.sql");
const GET: &str = include_str!("../sql/folder/get.sql");
const ID_OF: &str = include_str!("../sql/folder/id_of.sql");
const ROLES: &str = include_str!("../sql/folder/roles.sql");
const PICKED_PATH: &str = include_str!("../sql/folder/picked_path.sql");
const PATHS: &str = include_str!("../sql/folder/paths.sql");
const UPSERT: &str = include_str!("../sql/folder/upsert.sql");
const UNLIST_ALL: &str = include_str!("../sql/folder/unlist_all.sql");
const CLEAR_OBSERVED_ROLES: &str = include_str!("../sql/folder/clear_observed_roles.sql");
const ASSIGN_OBSERVED_ROLE: &str = include_str!("../sql/folder/assign_observed_role.sql");
const DROP_GONE: &str = include_str!("../sql/folder/drop_gone.sql");
const DROP_GONE_LABELS: &str = include_str!("../sql/label/drop_gone.sql");
const PLACEHOLDER: &str = include_str!("../sql/folder/placeholder.sql");
const RELEASE_ROLE: &str = include_str!("../sql/folder/release_role.sql");
const PICK_ROLE: &str = include_str!("../sql/folder/pick_role.sql");
const RESTORE_ROLE: &str = include_str!("../sql/folder/restore_role.sql");
const PICKS: &str = include_str!("../sql/folder/picks.sql");
const YIELD_ROLE: &str = include_str!("../sql/folder/yield_role.sql");
const RENAME: &str = include_str!("../sql/folder/rename.sql");
const REMOVE: &str = include_str!("../sql/folder/remove.sql");
const PROVIDER_LABELS: &str = include_str!("../sql/folder/provider_labels.sql");
const RENAME_LABEL: &str = include_str!("../sql/folder/rename_label.sql");

/// A folder as stored: what the listing says of it, and what the store keeps beside that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFolder {
    /// The row id, which the tables that name a folder hold.
    pub id: i64,
    pub folder: Folder,
    /// The role the folder plays: what the server called it, or what the person picked.
    pub role: Option<MailboxRole>,
    /// Whether the person picked the role, which no listing takes back.
    pub picked: bool,
    /// Whether the server lists it now. A folder the person picked a role for that the server no
    /// longer lists is kept, unlisted.
    pub listed: bool,
}

/// A folder as a listing gives it, with the role the caller's detection (special use, then name
/// heuristics) found for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub folder: Folder,
    pub role: Option<MailboxRole>,
}

/// The folders the server lists for `account`, by path.
pub async fn list(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<StoredFolder>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(|row| stored_of(account, row)).collect()
}

/// The folder of `account` at `path`, listed or not, if there is one.
pub async fn get(
    reads: &mut impl Reads,
    account: &AccountId,
    path: &str,
) -> Result<Option<StoredFolder>, StoreError> {
    let row = sqlx::query(GET)
        .bind(account.as_str())
        .bind(path)
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(|row| stored_of(account, row)).transpose()
}

/// The row id of the folder of `account` at `path`, if there is one.
pub async fn id_of(
    reads: &mut impl Reads,
    account: &AccountId,
    path: &str,
) -> Result<Option<i64>, StoreError> {
    Ok(sqlx::query_scalar::<_, i64>(ID_OF)
        .bind(account.as_str())
        .bind(path)
        .fetch_optional(reads.connection())
        .await?)
}

/// Which path plays which role on `account`, of the folders the server lists. A picked folder it
/// does not list plays none until it is listed again.
pub async fn roles(reads: &mut impl Reads, account: &AccountId) -> Result<FolderRoles, StoreError> {
    let rows = sqlx::query(ROLES)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    let mut roles = Vec::with_capacity(rows.len());
    for row in &rows {
        let role = role_from(&row.try_get::<String, _>("role")?)?;
        roles.push((row.try_get("path")?, role));
    }
    Ok(FolderRoles(roles))
}

/// The role the person picked each folder of `account` for, with its path, listed or not.
pub async fn picks(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<(MailboxRole, String)>, StoreError> {
    let rows = sqlx::query(PICKS)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter()
        .map(|row| {
            let role = role_from(&row.try_get::<String, _>("role")?)?;
            Ok((role, row.try_get("path")?))
        })
        .collect()
}

/// The folder the person picked for `role` on `account`, if they did and the server lists it.
pub(crate) async fn picked_path(
    reads: &mut impl Reads,
    account: &AccountId,
    role: MailboxRole,
) -> Result<Option<String>, StoreError> {
    Ok(sqlx::query_scalar::<_, String>(PICKED_PATH)
        .bind(account.as_str())
        .bind(role.word())
        .fetch_optional(reads.connection())
        .await?)
}

/// Writes what the server says of one folder (a listing of it, or a create), keeping its role.
pub async fn put(
    write: &mut Write,
    account: &AccountId,
    folder: &Folder,
) -> Result<(), StoreError> {
    sqlx::query(YIELD_ROLE)
        .bind(account.as_str())
        .bind(&folder.path)
        .execute(write.connection())
        .await?;
    upsert(write, account, folder).await?;
    write.touch(Areas::FOLDERS);
    Ok(())
}

/// Holds the folder at `path` as a listing would have made it, when none is held: an address or
/// a cursor in a mailbox needs its folder first, and the server has just named this one (a sync
/// of it, a move into it). A listing that comes later replaces it. [`mail_domain::JMAP_ALL`], the
/// one mailbox a JMAP account is held under, is the account itself and has no folder.
pub async fn hold(write: &mut Write, account: &AccountId, path: &str) -> Result<(), StoreError> {
    if path == mail_domain::JMAP_ALL || get(write, account, path).await?.is_some() {
        return Ok(());
    }
    let plain = Folder {
        account: account.clone(),
        path: path.to_owned(),
        delimiter: None,
        special: path
            .eq_ignore_ascii_case("INBOX")
            .then_some(SpecialUse::Inbox),
        subscription: mail_domain::Subscription::Subscribed,
        holds: mail_domain::Holds::Mail,
    };
    put(write, account, &plain).await
}

/// Replaces the account's folders with the server's listing. A folder the listing no longer has
/// goes, with whatever hangs on it, unless the person picked its role: it is kept, unlisted, and
/// meanwhile the server's own folder of that role plays it. So
/// does the label the server mirrored it as, once no message has it.
///
/// A folder takes the role the caller found for it unless the person picked it for another, and
/// only the first of two folders given one role has it. The caller lays queued folder work over
/// the listing first (`mail_domain::folder::layered`).
pub async fn replace_listing(
    write: &mut Write,
    account: &AccountId,
    listing: &[Listed],
) -> Result<(), StoreError> {
    sqlx::query(UNLIST_ALL)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    sqlx::query(CLEAR_OBSERVED_ROLES)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    for each in listing {
        upsert(write, account, &each.folder).await?;
    }
    for each in listing {
        if let Some(role) = each.role {
            sqlx::query(ASSIGN_OBSERVED_ROLE)
                .bind(role.word())
                .bind(account.as_str())
                .bind(&each.folder.path)
                .execute(write.connection())
                .await?;
        }
    }
    sqlx::query(DROP_GONE)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    let labels = sqlx::query(DROP_GONE_LABELS)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    write.touch(Areas::FOLDERS);
    if labels.rows_affected() > 0 {
        write.touch(Areas::LABELS);
    }
    Ok(())
}

/// Makes the folder at `path` the one that plays `role` on `account`, taking the role from
/// whichever had it, or leaves the role to the server again with `None`: it then plays the folder
/// the server called by that use, if there is one, until the next listing says. A path the server
/// does not list is kept, unlisted. [`StoreError::NotFound`] when there is no such account.
pub async fn pick_role(
    write: &mut Write,
    account: &AccountId,
    role: MailboxRole,
    path: Option<&str>,
) -> Result<(), StoreError> {
    if !crate::account::exists(write, account).await? {
        return Err(StoreError::NotFound { what: "account" });
    }
    sqlx::query(RELEASE_ROLE)
        .bind(account.as_str())
        .bind(role.word())
        .execute(write.connection())
        .await?;
    match path {
        Some(path) => {
            sqlx::query(PLACEHOLDER)
                .bind(account.as_str())
                .bind(path)
                .execute(write.connection())
                .await?;
            sqlx::query(PICK_ROLE)
                .bind(role.word())
                .bind(account.as_str())
                .bind(path)
                .execute(write.connection())
                .await?;
        }
        None => {
            sqlx::query(RESTORE_ROLE)
                .bind(role.word())
                .bind(account.as_str())
                .bind(SpecialUse::from(role).word())
                .execute(write.connection())
                .await?;
        }
    }
    sqlx::query(DROP_GONE)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    write.touch(Areas::FOLDERS);
    Ok(())
}

/// Renames the folder at `from` and everything beneath it (beneath is
/// [`mail_domain::folder::renamed`]'s to say), and the labels the server mirrors them as. Roles
/// and everything that names a folder by its row stay with it, and the rules and saved views that
/// name it by its path or its label's name are rewritten to follow. [`StoreError::NotFound`] when
/// there is no folder at `from`; [`StoreError::Conflict`] when a name it would take is held.
pub async fn rename(
    write: &mut Write,
    account: &AccountId,
    from: &str,
    to: &str,
    delimiter: Option<char>,
) -> Result<(), StoreError> {
    let paths = sqlx::query_scalar::<_, String>(PATHS)
        .bind(account.as_str())
        .fetch_all(write.connection())
        .await?;
    if !paths.iter().any(|path| path == from) {
        return Err(StoreError::NotFound { what: "folder" });
    }
    for old in &paths {
        if let Some(new) = renamed(old, from, to, delimiter) {
            sqlx::query(RENAME)
                .bind(new)
                .bind(account.as_str())
                .bind(old)
                .execute(write.connection())
                .await?;
        }
    }
    // Where mailboxes are labels, the server's labels carry the same names. Only the server's: a
    // label the user made that shares a name is theirs, and stays.
    let labels = sqlx::query(PROVIDER_LABELS)
        .bind(account.as_str())
        .fetch_all(write.connection())
        .await?;
    let mut relabelled: Vec<(String, String)> = Vec::new();
    for label in &labels {
        let name: String = label.try_get("name")?;
        if let Some(new) = renamed(&name, from, to, delimiter) {
            sqlx::query(RENAME_LABEL)
                .bind(&new)
                .bind(label.try_get::<Vec<u8>, _>("id")?)
                .execute(write.connection())
                .await?;
            relabelled.push((name, new));
        }
    }
    write.touch(Areas::FOLDERS);
    if !relabelled.is_empty() {
        write.touch(Areas::LABELS);
    }
    follow(write, account, from, to, delimiter, &relabelled).await
}

/// Rewrites the rules and saved views that name what [`rename`] moved.
async fn follow(
    write: &mut Write,
    account: &AccountId,
    from: &str,
    to: &str,
    delimiter: Option<char>,
    relabelled: &[(String, String)],
) -> Result<(), StoreError> {
    let folder = |path: &str| renamed(path, from, to, delimiter);
    let label = |name: &str| {
        relabelled
            .iter()
            .find(|(old, _)| old == name)
            .map(|(_, new)| new.clone())
    };
    for mut rule in rule::list(write, account).await? {
        let actions = actions_renamed(&rule.actions, &label, &folder);
        let filter = filter_moved(&rule.filter, account, &folder);
        if actions.is_none() && filter.is_none() {
            continue;
        }
        if let Some(actions) = actions {
            rule.actions = actions;
        }
        if let Some(filter) = filter {
            rule.filter = filter;
        }
        rule::put(write, &rule).await?;
    }
    for mut view in view::list(write).await? {
        if let Some(filter) = filter_moved(&view.filter, account, &folder) {
            view.filter = filter;
            view::put(write, &view).await?;
        }
    }
    Ok(())
}

/// Removes the folder at `path`, with what hangs on it. Whether there was one.
pub async fn remove(
    write: &mut Write,
    account: &AccountId,
    path: &str,
) -> Result<bool, StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(account.as_str())
        .bind(path)
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::FOLDERS);
    Ok(true)
}

async fn upsert(write: &mut Write, account: &AccountId, folder: &Folder) -> Result<(), StoreError> {
    sqlx::query(UPSERT)
        .bind(account.as_str())
        .bind(&folder.path)
        .bind(folder.delimiter.map(String::from))
        .bind(folder.special.map(Word::word))
        .bind(codec::is_subscribed(folder.subscription))
        .bind(codec::holds_mail(folder.holds))
        .execute(write.connection())
        .await?;
    Ok(())
}

fn role_from(word: &str) -> Result<MailboxRole, StoreError> {
    MailboxRole::from_word(word).map_err(unreadable("folder role"))
}

/// A folder out of a row of the folder statements.
fn stored_of(account: &AccountId, row: &SqliteRow) -> Result<StoredFolder, StoreError> {
    let special = row
        .try_get::<Option<String>, _>("special_use")?
        .map(|word| SpecialUse::from_word(&word))
        .transpose()
        .map_err(unreadable("folder special use"))?;
    let role = row
        .try_get::<Option<String>, _>("role")?
        .map(|word| role_from(&word))
        .transpose()?;
    Ok(StoredFolder {
        id: row.try_get("id")?,
        folder: Folder {
            account: account.clone(),
            path: row.try_get("path")?,
            delimiter: row
                .try_get::<Option<String>, _>("delimiter")?
                .and_then(|text| text.chars().next()),
            special,
            subscription: codec::subscription_of(row.try_get("subscribed")?),
            holds: codec::holds_of(row.try_get("holds_mail")?),
        },
        role,
        picked: row.try_get("role_picked")?,
        listed: row.try_get("listed")?,
    })
}
