//! Accounts, the identities they send as, the signatures of those, and the push state of a Graph
//! account: the tables `account`, `identity`, `signature` and `graph_push`.
//!
//! An account row also holds what were six tables (its capabilities, the person's preferences,
//! how its passes ended, its notify floor). The folder roles are not among them: they are
//! `folder.role`, and [`caps`] lays them over what the server was observed to support.
//!
//! Identities and signatures are published as their account: a write to one touches the account.
//! A write fn that fails has half-written nothing the caller should keep: drop the [`Write`].

use jiff::Timestamp;
use mail_domain::{AccountCaps, AccountId, AccountPlan, FolderRoles, MailboxRole};
use sqlx::Row;
use sqlx::sqlite::{SqliteQueryResult, SqliteRow};

use crate::codec::{self, from_json, to_json, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, blocked, folder};

mod graph_push;
mod identity;
mod signature;
#[cfg(test)]
mod tests;

pub use graph_push::{
    GraphPush, Registered, Subscribed, graph_push, push_registered, push_subscribed, set_push_relay,
};
pub use identity::{
    identities, identity, identity_addresses, identity_for_address, insert_identity,
    remove_identity, set_default_identity, update_identity,
};
pub use signature::{
    default_signature, put_signature, remove_signature, set_signature, signature, signatures,
};

const GET: &str = include_str!("../sql/account/get.sql");
const BY_ADDRESS: &str = include_str!("../sql/account/by_address.sql");
const LIST: &str = include_str!("../sql/account/list.sql");
const COUNT: &str = include_str!("../sql/account/count.sql");
const EXISTS: &str = include_str!("../sql/account/exists.sql");
const UPSERT: &str = include_str!("../sql/account/upsert.sql");
const UPDATE_PLAN: &str = include_str!("../sql/account/update_plan.sql");
const REMOVE: &str = include_str!("../sql/account/remove.sql");
const CAPS_GET: &str = include_str!("../sql/account/caps_get.sql");
const CAPS_PUT: &str = include_str!("../sql/account/caps_put.sql");
const SEND_LIMIT_GET: &str = include_str!("../sql/account/send_limit_get.sql");
const SEND_LIMIT_PUT: &str = include_str!("../sql/account/send_limit_put.sql");
const SET_DESCRIPTION: &str = include_str!("../sql/account/set_description.sql");
const SET_SYNCING: &str = include_str!("../sql/account/set_syncing.sql");
const SET_KEEP_LABELS: &str = include_str!("../sql/account/set_keep_labels.sql");
const NOTIFY_ARM: &str = include_str!("../sql/account/notify_arm.sql");
const NOTIFY_GET: &str = include_str!("../sql/account/notify_get.sql");
const PASS_FINISHED: &str = include_str!("../sql/account/pass_finished.sql");
const PASS_FAILED: &str = include_str!("../sql/account/pass_failed.sql");
const PASSES_GET: &str = include_str!("../sql/account/passes_get.sql");

/// Whether an account syncs. Paused, it keeps its mail and its settings and is left out of every
/// pass until it is switched back on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Syncing {
    #[default]
    On,
    Paused,
}

/// How an account's passes last ended: the freshness a window shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Passes {
    /// When a pass last ran to its end, whatever trouble it met on the way. `None` until one has.
    pub finished: Option<Timestamp>,
    /// The failure that ended the latest pass, when the latest pass failed. A pass that finishes
    /// clears it.
    pub failed: Option<PassFailed>,
}

/// A pass that could not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassFailed {
    pub at: Timestamp,
    /// What a person was told.
    pub why: String,
}

/// One account as it is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredAccount {
    pub id: AccountId,
    /// The plan, its `identities` filled from the identity table.
    pub plan: AccountPlan,
    /// What the account is called in the window in place of its address.
    pub description: Option<String>,
    /// What the server was last observed to support, as the person has it ([`caps`]). `None`
    /// until something has connected.
    pub caps: Option<AccountCaps>,
    /// The largest message, in octets, its sending server said it takes.
    pub send_limit: Option<u64>,
    pub syncing: Syncing,
    /// Whether labels are written to the server as keywords where it takes them.
    pub keep_labels: bool,
    /// When the account was first watched for new mail, if it has been.
    pub notify_from: Option<Timestamp>,
    pub passes: Passes,
    pub created_at: Timestamp,
}

/// An account to write.
#[derive(Debug, Clone, Copy)]
pub struct NewAccount<'a> {
    pub id: &'a AccountId,
    /// The plan; its `identities` are written with it, each left as it is if already stored.
    pub plan: &'a AccountPlan,
    /// What the server is expected to support, which a real connection later replaces.
    pub caps: Option<&'a AccountCaps>,
    /// When the account was created; kept as it was if the address is already here.
    pub at: Timestamp,
}

/// Every account, oldest first. One whose row this build cannot read is left out, with a
/// warning; [`get`] says why.
pub async fn list(reads: &mut impl Reads) -> Result<Vec<StoredAccount>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    let mut accounts = Vec::with_capacity(rows.len());
    for row in &rows {
        match read_account(reads, row).await {
            Ok(account) => accounts.push(account),
            // One account this build cannot read does not hide the others: it is left out here,
            // and asked for by its id ([`get`]) it says why.
            Err(StoreError::Unreadable { what, why }) => {
                log::warn!("an account is left out of the list: its {what} cannot be read: {why}");
            }
            Err(other) => return Err(other),
        }
    }
    Ok(accounts)
}

/// How many accounts are stored, the ones [`list`] leaves out for not reading included.
pub async fn count(reads: &mut impl Reads) -> Result<u64, StoreError> {
    let rows = sqlx::query_scalar::<_, i64>(COUNT)
        .fetch_one(reads.connection())
        .await?;
    // A count of rows is never negative.
    Ok(u64::try_from(rows).unwrap_or_default())
}

/// The account with this id, if there is one.
pub async fn get(
    reads: &mut impl Reads,
    id: &AccountId,
) -> Result<Option<StoredAccount>, StoreError> {
    let row = sqlx::query(GET)
        .bind(id.as_str())
        .fetch_optional(reads.connection())
        .await?;
    match row {
        Some(row) => Ok(Some(read_account(reads, &row).await?)),
        None => Ok(None),
    }
}

/// The account with this address, compared as written.
pub async fn by_address(
    reads: &mut impl Reads,
    address: &str,
) -> Result<Option<StoredAccount>, StoreError> {
    let row = sqlx::query(BY_ADDRESS)
        .bind(address)
        .fetch_optional(reads.connection())
        .await?;
    match row {
        Some(row) => Ok(Some(read_account(reads, &row).await?)),
        None => Ok(None),
    }
}

/// Whether there is an account with this id.
pub(crate) async fn exists(reads: &mut impl Reads, id: &AccountId) -> Result<bool, StoreError> {
    let found = sqlx::query_scalar::<_, i64>(EXISTS)
        .bind(id.as_str())
        .fetch_optional(reads.connection())
        .await?;
    Ok(found.is_some())
}

/// Writes an account and its identities, or only brings up to date the one already here with
/// this address (its id, its creation time and the identities stored stay; its plan and, when
/// given, its capabilities are replaced). [`StoreError::Conflict`] when the address is held by an
/// account with another id, or an identity cannot go with it.
pub async fn put(write: &mut Write, new: &NewAccount<'_>) -> Result<(), StoreError> {
    let plan = new.plan;
    let caps = new
        .caps
        .map(|caps| to_json("account caps", &observed(caps)))
        .transpose()?;
    let before = blocked::footing(write).await?;
    sqlx::query(UPSERT)
        .bind(new.id.as_str())
        .bind(&plan.address)
        .bind(to_json("account incoming", &plan.incoming)?)
        .bind(to_json("account outgoing", &plan.outgoing)?)
        .bind(to_json("account auth", &plan.auth)?)
        .bind(caps)
        .bind(new.caps.map(|caps| codec::millis(caps.observed_at)))
        .bind(codec::millis(new.at))
        .execute(write.connection())
        .await?;
    for each in &plan.identities {
        identity::insert_stored(write.connection(), new.id, each).await?;
    }
    blocked::moved(write, before).await?;
    write.touch_account(new.id.clone());
    Ok(())
}

/// Replaces the account's plan. [`StoreError::NotFound`] when there is no such account.
pub async fn update_plan(
    write: &mut Write,
    id: &AccountId,
    plan: &AccountPlan,
) -> Result<(), StoreError> {
    let before = blocked::footing(write).await?;
    let done = sqlx::query(UPDATE_PLAN)
        .bind(&plan.address)
        .bind(to_json("account incoming", &plan.incoming)?)
        .bind(to_json("account outgoing", &plan.outgoing)?)
        .bind(to_json("account auth", &plan.auth)?)
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    changed(done, "account")?;
    blocked::moved(write, before).await?;
    write.touch_account(id.clone());
    Ok(())
}

/// Removes the account and, with it, everything of its that the schema keeps under it: its
/// identities, folders, labels, threads, messages and the rest. Whether there was one.
pub async fn remove(write: &mut Write, id: &AccountId) -> Result<bool, StoreError> {
    // The search index is keyed by the messages' row ids, which go with them.
    crate::search::forget_account(write, id).await?;
    let before = blocked::footing(write).await?;
    let done = sqlx::query(REMOVE)
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    blocked::moved(write, before).await?;
    write.touch_account(id.clone());
    write.touch_every_thread();
    write.touch(Areas::all());
    Ok(true)
}

/// What `id`'s server was last observed to support, with the folders the account plays roles
/// with ([`folder::roles`]) and the person's choices laid over it. `None` when nothing has
/// connected yet, which a caller reads as "assume nothing", and when there is no such account.
pub async fn caps(
    reads: &mut impl Reads,
    id: &AccountId,
) -> Result<Option<AccountCaps>, StoreError> {
    let row = sqlx::query(CAPS_GET)
        .bind(id.as_str())
        .fetch_optional(reads.connection())
        .await?;
    let Some(row) = row else { return Ok(None) };
    match row.try_get::<Option<String>, _>("caps")? {
        Some(text) => Ok(Some(
            chosen_caps(reads, id, &text, row.try_get("keep_labels")?).await?,
        )),
        None => Ok(None),
    }
}

/// Writes what the server was observed to support, replacing what was. The roles of the folders
/// in `caps.folders` are not kept here: they are `folder.role`, which a listing sets
/// ([`folder::replace_listing`]). [`StoreError::NotFound`] when there is no such account.
pub async fn put_caps(
    write: &mut Write,
    id: &AccountId,
    caps: &AccountCaps,
) -> Result<(), StoreError> {
    let done = sqlx::query(CAPS_PUT)
        .bind(to_json("account caps", &observed(caps))?)
        .bind(codec::millis(caps.observed_at))
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    changed(done, "account")?;
    write.touch_account(id.clone());
    Ok(())
}

/// The largest message, in octets, that `id`'s sending server said it takes. `None` when it
/// stated none, nothing has asked it yet, or there is no such account.
pub async fn send_limit(reads: &mut impl Reads, id: &AccountId) -> Result<Option<u64>, StoreError> {
    let stored = sqlx::query_scalar::<_, Option<i64>>(SEND_LIMIT_GET)
        .bind(id.as_str())
        .fetch_optional(reads.connection())
        .await?;
    // A negative number is never written; one found is read as no limit stated.
    Ok(stored
        .flatten()
        .and_then(|octets| u64::try_from(octets).ok()))
}

/// Writes down what `id`'s sending server said of its largest message, `None` when it stated
/// none. [`StoreError::NotFound`] when there is no such account.
pub async fn put_send_limit(
    write: &mut Write,
    id: &AccountId,
    octets: Option<u64>,
) -> Result<(), StoreError> {
    let done = sqlx::query(SEND_LIMIT_PUT)
        .bind(octets.map(|octets| i64::try_from(octets).unwrap_or(i64::MAX)))
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    changed(done, "account")?;
    write.touch_account(id.clone());
    Ok(())
}

/// Calls the account `description` in the window, or by its address again with `None` or a blank
/// one. [`StoreError::NotFound`] when there is no such account.
pub async fn set_description(
    write: &mut Write,
    id: &AccountId,
    description: Option<&str>,
) -> Result<(), StoreError> {
    let description = description.map(str::trim).filter(|text| !text.is_empty());
    let done = sqlx::query(SET_DESCRIPTION)
        .bind(description)
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    changed(done, "account")?;
    write.touch_account(id.clone());
    Ok(())
}

/// Pauses the account's syncing, or lets it sync again. [`StoreError::NotFound`] when there is
/// no such account.
pub async fn set_syncing(
    write: &mut Write,
    id: &AccountId,
    syncing: Syncing,
) -> Result<(), StoreError> {
    let done = sqlx::query(SET_SYNCING)
        .bind(syncing == Syncing::Paused)
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    changed(done, "account")?;
    write.touch_account(id.clone());
    Ok(())
}

/// Keeps the account's labels on the server as keywords, or keeps them here alone again.
/// Queueing the labels already on messages is the caller's, in the same write.
/// [`StoreError::NotFound`] when there is no such account.
pub async fn set_keep_labels(
    write: &mut Write,
    id: &AccountId,
    keep: bool,
) -> Result<(), StoreError> {
    let done = sqlx::query(SET_KEEP_LABELS)
        .bind(keep)
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    changed(done, "account")?;
    write.touch_account(id.clone());
    Ok(())
}

/// When the account was first watched, writing `now` if nothing has watched it before. The
/// first writer wins and every later call reads what it wrote, and touches nothing.
/// [`StoreError::NotFound`] when there is no such account.
pub async fn arm_notify_floor(
    write: &mut Write,
    id: &AccountId,
    now: Timestamp,
) -> Result<Timestamp, StoreError> {
    let armed = sqlx::query(NOTIFY_ARM)
        .bind(codec::millis(now))
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    if armed.rows_affected() > 0 {
        write.touch_account(id.clone());
    }
    let stored = sqlx::query_scalar::<_, Option<i64>>(NOTIFY_GET)
        .bind(id.as_str())
        .fetch_optional(write.connection())
        .await?
        .flatten()
        .ok_or(StoreError::NotFound { what: "account" })?;
    codec::instant_from(stored).map_err(unreadable("notify floor"))
}

/// A pass of the account ran to its end at `at`: its mail is as current as that, and any failure
/// recorded before is over. [`StoreError::NotFound`] when there is no such account.
pub async fn pass_finished(
    write: &mut Write,
    id: &AccountId,
    at: Timestamp,
) -> Result<(), StoreError> {
    let done = sqlx::query(PASS_FINISHED)
        .bind(codec::millis(at))
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    changed(done, "account")?;
    write.touch_account(id.clone());
    Ok(())
}

/// A pass of the account could not run, at `at`, for `why`; when a pass last finished is kept.
/// [`StoreError::NotFound`] when there is no such account.
pub async fn pass_failed(
    write: &mut Write,
    id: &AccountId,
    at: Timestamp,
    why: &str,
) -> Result<(), StoreError> {
    let done = sqlx::query(PASS_FAILED)
        .bind(codec::millis(at))
        .bind(why)
        .bind(id.as_str())
        .execute(write.connection())
        .await?;
    changed(done, "account")?;
    write.touch_account(id.clone());
    Ok(())
}

/// How the account's passes last ended; `None` when there is no such account.
pub async fn passes(reads: &mut impl Reads, id: &AccountId) -> Result<Option<Passes>, StoreError> {
    let row = sqlx::query(PASSES_GET)
        .bind(id.as_str())
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| passes_of(&row)).transpose()
}

/// [`StoreError::NotFound`] for a statement that changed no row.
pub(crate) fn changed(done: SqliteQueryResult, what: &'static str) -> Result<(), StoreError> {
    if done.rows_affected() == 0 {
        Err(StoreError::NotFound { what })
    } else {
        Ok(())
    }
}

/// The capabilities as stored: what was observed, without the folder roles, which are the folder
/// table's.
fn observed(caps: &AccountCaps) -> AccountCaps {
    AccountCaps {
        folders: FolderRoles::default(),
        ..caps.clone()
    }
}

/// An account out of a row of the account statements.
async fn read_account(
    reads: &mut impl Reads,
    row: &SqliteRow,
) -> Result<StoredAccount, StoreError> {
    let id =
        codec::account_from(&row.try_get::<String, _>("id")?).map_err(unreadable("account id"))?;
    let plan = AccountPlan {
        address: row.try_get("address")?,
        incoming: from_json("account incoming", &row.try_get::<String, _>("incoming")?)?,
        outgoing: from_json("account outgoing", &row.try_get::<String, _>("outgoing")?)?,
        auth: from_json("account auth", &row.try_get::<String, _>("auth")?)?,
        identities: identity::identities(reads, &id).await?,
    };
    let keep_labels: bool = row.try_get("keep_labels")?;
    let caps = match row.try_get::<Option<String>, _>("caps")? {
        Some(text) => Some(chosen_caps(reads, &id, &text, keep_labels).await?),
        None => None,
    };
    Ok(StoredAccount {
        description: row.try_get("description")?,
        caps,
        send_limit: row
            .try_get::<Option<i64>, _>("send_limit")?
            .and_then(|octets| u64::try_from(octets).ok()),
        syncing: if row.try_get::<bool, _>("paused")? {
            Syncing::Paused
        } else {
            Syncing::On
        },
        keep_labels,
        notify_from: codec::instant_opt(row.try_get("notify_from")?)
            .map_err(unreadable("notify floor"))?,
        passes: passes_of(row)?,
        created_at: codec::instant_from(row.try_get("created_at")?)
            .map_err(unreadable("account created_at"))?,
        plan,
        id,
    })
}

fn passes_of(row: &SqliteRow) -> Result<Passes, StoreError> {
    let finished =
        codec::instant_opt(row.try_get("pass_done_at")?).map_err(unreadable("pass finished"))?;
    let failed = codec::instant_opt(row.try_get("pass_failed_at")?)
        .map_err(unreadable("pass failed"))?
        .map(|at| -> Result<PassFailed, StoreError> {
            Ok(PassFailed {
                at,
                // A failure kept without words reads as an empty reason: no failure is lost.
                why: row
                    .try_get::<Option<String>, _>("pass_failed_why")?
                    .unwrap_or_default(),
            })
        })
        .transpose()?;
    Ok(Passes { finished, failed })
}

/// The stored capabilities `text` as the person has them: the folder table's roles, which already
/// hold their picks, with the archive folder they picked and their keyword choice laid over by
/// [`mail_logic::accounts::as_chosen`].
async fn chosen_caps(
    reads: &mut impl Reads,
    id: &AccountId,
    text: &str,
    keep_labels: bool,
) -> Result<AccountCaps, StoreError> {
    let mut caps: AccountCaps = from_json("account caps", text)?;
    caps.folders = folder::roles(reads, id).await?;
    let picks: Vec<(MailboxRole, String)> = folder::picked_path(reads, id, MailboxRole::Archive)
        .await?
        .map(|path| (MailboxRole::Archive, path))
        .into_iter()
        .collect();
    Ok(mail_logic::accounts::as_chosen(caps, &picks, keep_labels))
}
