//! What an account's server has not taken of what is kept here, its rules and its vacation reply:
//! the table `server_owed`. A change here owes the server in the transaction that keeps it
//! ([`crate::rule`]); sending clears it with [`taken`] only up to the change that was sent, so one
//! made while the server was being asked stays owed.

use mail_domain::AccountId;
use mail_logic::rules::server::{Again, Owed, Refusal, ServerCopy};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, DecodeError, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

#[cfg(test)]
mod tests;

const OWE: &str = include_str!("../sql/owed/owe.sql");
const OWE_ALL: &str = include_str!("../sql/owed/owe_all.sql");
const OWE_BY_RULE: &str = include_str!("../sql/owed/owe_by_rule.sql");
const GET: &str = include_str!("../sql/owed/get.sql");
const TAKEN: &str = include_str!("../sql/owed/taken.sql");
const REFUSED: &str = include_str!("../sql/owed/refused.sql");
const FORGIVE: &str = include_str!("../sql/owed/forgive.sql");
const REACHED: &str = include_str!("../sql/owed/reached.sql");
const EVER_TAKEN: &str = include_str!("../sql/owed/ever_taken.sql");
const FOUND_NONE: &str = include_str!("../sql/owed/found_none.sql");
const NOTHING_THERE: &str = include_str!("../sql/owed/nothing_there.sql");

/// Which change of a copy is kept here: what a send notes before it reads what it sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change(i64);

fn word(copy: ServerCopy) -> &'static str {
    match copy {
        ServerCopy::Rules => "rules",
        ServerCopy::Reply => "reply",
    }
}

async fn row(
    reads: &mut impl Reads,
    account: &AccountId,
    copy: ServerCopy,
) -> Result<Option<SqliteRow>, StoreError> {
    Ok(sqlx::query(GET)
        .bind(account.as_str())
        .bind(word(copy))
        .fetch_optional(reads.connection())
        .await?)
}

/// The change of `copy` kept here; `None` when it has never been changed.
pub async fn change(
    reads: &mut impl Reads,
    account: &AccountId,
    copy: ServerCopy,
) -> Result<Option<Change>, StoreError> {
    row(reads, account, copy)
        .await?
        .map(|row| Ok::<_, StoreError>(Change(row.try_get("change")?)))
        .transpose()
}

/// What the account's server is owed of `copy`; `None` when it holds what is kept here.
pub async fn owed(
    reads: &mut impl Reads,
    account: &AccountId,
    copy: ServerCopy,
) -> Result<Option<Owed>, StoreError> {
    let Some(row) = row(reads, account, copy).await? else {
        return Ok(None);
    };
    let (change, taken): (i64, i64) = (row.try_get("change")?, row.try_get("taken")?);
    if change <= taken {
        return Ok(None);
    }
    owed_of(&row).map(Some)
}

fn owed_of(row: &SqliteRow) -> Result<Owed, StoreError> {
    let what = "what a server is owed";
    let unknown =
        |kind: &'static str, word: String| unreadable(what)(DecodeError::Word { kind, word });
    let again = match row.try_get::<String, _>("again")?.as_str() {
        "now" => Again::Now,
        "never" => Again::Never,
        "at" => Again::At(
            codec::instant_opt(row.try_get("retry_at")?)
                .map_err(unreadable(what))?
                // a wait with no time is over
                .unwrap_or_default(),
        ),
        other => return Err(unknown("retry", other.to_owned())),
    };
    let detail = || -> Result<String, StoreError> {
        // a refusal that says nothing has nothing to show
        Ok(row
            .try_get::<Option<String>, _>("detail")?
            .unwrap_or_default())
    };
    let refused = match row.try_get::<Option<String>, _>("refusal")?.as_deref() {
        None => None,
        Some("said") => Some(Refusal::Said(detail()?)),
        Some("other_script") => Some(Refusal::OtherScript(detail()?)),
        Some("no_vacation") => Some(Refusal::NoVacation),
        Some("reply_not_begun") => Some(Refusal::ReplyNotBegun),
        Some("no_service") => Some(Refusal::NoService),
        Some(other) => return Err(unknown("refusal", other.to_owned())),
    };
    Ok(Owed {
        failures: row.try_get("failures")?,
        again,
        refused,
    })
}

/// Notes that the account's server now holds `copy` as it stood at `change`. A later change stays
/// owed; so does a newer one a slower send has just written over.
pub async fn taken(
    write: &mut Write,
    account: &AccountId,
    copy: ServerCopy,
    change: Change,
) -> Result<(), StoreError> {
    let done = sqlx::query(TAKEN)
        .bind(change.0)
        .bind(account.as_str())
        .bind(word(copy))
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::RULES);
    }
    Ok(())
}

/// Notes that the account's server took `copy` when nothing had ever changed it here, so that
/// [`ever_taken`] knows. Nothing for one already recorded.
pub async fn reached(
    write: &mut Write,
    account: &AccountId,
    copy: ServerCopy,
) -> Result<(), StoreError> {
    sqlx::query(REACHED)
        .bind(account.as_str())
        .bind(word(copy))
        .execute(write.connection())
        .await?;
    Ok(())
}

/// Whether the account's server has ever taken `copy`.
pub async fn ever_taken(
    reads: &mut impl Reads,
    account: &AccountId,
    copy: ServerCopy,
) -> Result<bool, StoreError> {
    Ok(sqlx::query(EVER_TAKEN)
        .bind(account.as_str())
        .bind(word(copy))
        .fetch_optional(reads.connection())
        .await?
        .is_some())
}

/// Whether the service `copy` goes to was found not to be there, and has not taken it since. A
/// change here and a sign-in keep that.
pub async fn found_none(
    reads: &mut impl Reads,
    account: &AccountId,
    copy: ServerCopy,
) -> Result<bool, StoreError> {
    Ok(sqlx::query(FOUND_NONE)
        .bind(account.as_str())
        .bind(word(copy))
        .fetch_optional(reads.connection())
        .await?
        .is_some())
}

/// Notes that there is nothing on the server for `change` of `copy` to change: it is no longer
/// owed, and the service stays found not to be there. Nothing for one that has since changed, or
/// for a server that has ever taken it.
pub async fn nothing_there(
    write: &mut Write,
    account: &AccountId,
    copy: ServerCopy,
    change: Change,
) -> Result<(), StoreError> {
    let done = sqlx::query(NOTHING_THERE)
        .bind(account.as_str())
        .bind(word(copy))
        .bind(change.0)
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::RULES);
    }
    Ok(())
}

/// Notes that sending `change` of `copy` failed, why, and when it is next tried. Nothing is noted
/// of one that has since changed, which has not been tried.
pub async fn refused(
    write: &mut Write,
    account: &AccountId,
    copy: ServerCopy,
    change: Change,
    why: &Refusal,
    again: Again,
) -> Result<(), StoreError> {
    let (again, at) = match again {
        Again::Now => ("now", None),
        Again::At(at) => ("at", Some(codec::millis(at))),
        Again::Never => ("never", None),
    };
    let (refusal, detail) = match why {
        Refusal::Said(said) => ("said", Some(said.as_str())),
        Refusal::OtherScript(name) => ("other_script", Some(name.as_str())),
        Refusal::NoVacation => ("no_vacation", None),
        Refusal::ReplyNotBegun => ("reply_not_begun", None),
        Refusal::NoService => ("no_service", None),
    };
    let done = sqlx::query(REFUSED)
        .bind(again)
        .bind(at)
        .bind(refusal)
        .bind(detail)
        .bind(account.as_str())
        .bind(word(copy))
        .bind(change.0)
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::RULES);
    }
    Ok(())
}

/// Has everything the account's server is owed tried at the next pass: what a sign-in does.
pub async fn forgive(write: &mut Write, account: &AccountId) -> Result<(), StoreError> {
    let done = sqlx::query(FORGIVE)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::RULES);
    }
    Ok(())
}

/// Notes that `copy` changed here.
pub(crate) async fn owe(
    write: &mut Write,
    account: &AccountId,
    copy: ServerCopy,
) -> Result<(), StoreError> {
    sqlx::query(OWE)
        .bind(account.as_str())
        .bind(word(copy))
        .execute(write.connection())
        .await?;
    write.touch(Areas::RULES);
    Ok(())
}

/// Notes that `copy` changed here for every account: what is kept for all of them did.
pub(crate) async fn owe_all(write: &mut Write, copy: ServerCopy) -> Result<(), StoreError> {
    sqlx::query(OWE_ALL)
        .bind(word(copy))
        .execute(write.connection())
        .await?;
    write.touch(Areas::RULES);
    Ok(())
}

/// Notes that the rules of the account `rule` belongs to changed. Nothing for one that is gone.
pub(crate) async fn owe_for_rule(write: &mut Write, rule: Vec<u8>) -> Result<(), StoreError> {
    sqlx::query(OWE_BY_RULE)
        .bind(rule)
        .execute(write.connection())
        .await?;
    Ok(())
}
