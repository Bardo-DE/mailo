//! Rules and the vacation reply: the tables `rule`, `rule_replied`, `held_forward` and
//! `vacation`. Local rows;
//! a server's copy is a Sieve script built from them. A rule's filter and actions, and a
//! vacation, are read back whole and evaluated in Rust. Every change here owes the account's
//! server it ([`crate::owed`]).

use jiff::Timestamp;
use mail_domain::{
    AccountId, AfterMatch, MessageId, Rule, RuleAction, RuleId, RuleState, Vacation,
};
use mail_logic::rules::server::ServerCopy;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, Word, from_json, to_json, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, account};

#[cfg(test)]
mod tests;

const LIST: &str = include_str!("../sql/rule/list.sql");
const NAME_TAKEN: &str = include_str!("../sql/rule/name_taken.sql");
const UPSERT: &str = include_str!("../sql/rule/upsert.sql");
const SET_POSITION: &str = include_str!("../sql/rule/set_position.sql");
const SET_STATE: &str = include_str!("../sql/rule/set_state.sql");
const REMOVE: &str = include_str!("../sql/rule/remove.sql");
const REPLIED_AT: &str = include_str!("../sql/rule/replied_at.sql");
const REPLIED_PUT: &str = include_str!("../sql/rule/replied_put.sql");
const HOLD_FORWARD: &str = include_str!("../sql/rule/hold_forward.sql");
const HELD_FORWARDS: &str = include_str!("../sql/rule/held_forwards.sql");
const RELEASE_FORWARD: &str = include_str!("../sql/rule/release_forward.sql");
const VACATION_GET: &str = include_str!("../sql/rule/vacation_get.sql");
const VACATION_PUT: &str = include_str!("../sql/rule/vacation_put.sql");
const VACATION_REMOVE: &str = include_str!("../sql/rule/vacation_remove.sql");

/// A rule's forward that waits for attachments the server still has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldForward {
    pub id: HeldForwardId,
    pub account: AccountId,
    /// `None` once the message has been deleted.
    pub message: Option<MessageId>,
    /// The address it goes to.
    pub to: String,
    /// The message's subject, to say what was not forwarded.
    pub subject: String,
    /// The rule that asks for it.
    pub rule: RuleId,
    pub held_at: Timestamp,
}

/// Which held forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeldForwardId(i64);

/// Holds the forward of `message`, called `subject`, to `to`, that `rule` asks for. One already
/// held for the three stays, as old as it was.
pub async fn hold_forward(
    write: &mut Write,
    account: &AccountId,
    rule: RuleId,
    message: MessageId,
    to: &str,
    subject: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    sqlx::query(HOLD_FORWARD)
        .bind(account.as_str())
        .bind(codec::id_blob(message.as_uuid()))
        .bind(to)
        .bind(subject)
        .bind(codec::id_blob(rule.as_uuid()))
        .bind(codec::millis(now))
        .execute(write.connection())
        .await?;
    Ok(())
}

/// The forwards `account` holds, oldest first.
pub async fn held_forwards(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<HeldForward>, StoreError> {
    sqlx::query(HELD_FORWARDS)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?
        .iter()
        .map(|row| {
            Ok(HeldForward {
                id: HeldForwardId(row.try_get("id")?),
                account: account.clone(),
                message: row
                    .try_get::<Option<Vec<u8>>, _>("message")?
                    .map(|bytes| crate::message::message_id(&bytes))
                    .transpose()?,
                to: row.try_get("recipient")?,
                subject: row.try_get("subject")?,
                rule: codec::id_from(&row.try_get::<Vec<u8>, _>("rule")?)
                    .map(RuleId::from_uuid)
                    .map_err(codec::unreadable("held forward"))?,
                held_at: codec::instant_from(row.try_get("held_at")?)
                    .map_err(codec::unreadable("held forward"))?,
            })
        })
        .collect()
}

/// Lets go of a held forward, and says whether it was still held: of two that would make it, one
/// is told so.
pub async fn release_forward(write: &mut Write, id: HeldForwardId) -> Result<bool, StoreError> {
    let done = sqlx::query(RELEASE_FORWARD)
        .bind(id.0)
        .execute(write.connection())
        .await?;
    Ok(done.rows_affected() > 0)
}

/// The account's rules in the order they run: by position, then by name.
pub async fn list(reads: &mut impl Reads, account: &AccountId) -> Result<Vec<Rule>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(rule_of).collect()
}

/// Keeps a rule, replacing the one with its id. [`StoreError::Conflict`] when another rule of the
/// account has its name, or there is no such account.
pub async fn put(write: &mut Write, rule: &Rule) -> Result<(), StoreError> {
    // Asked rather than left to the UNIQUE key, so the refusal names the rule.
    let taken = sqlx::query(NAME_TAKEN)
        .bind(rule.account.as_str())
        .bind(&rule.name)
        .bind(codec::id_blob(rule.id.as_uuid()))
        .fetch_optional(write.connection())
        .await?;
    if taken.is_some() {
        return Err(StoreError::Conflict {
            why: format!("there is already a rule called {:?}", rule.name),
        });
    }
    sqlx::query(UPSERT)
        .bind(codec::id_blob(rule.id.as_uuid()))
        .bind(rule.account.as_str())
        .bind(&rule.name)
        .bind(rule.position)
        .bind(rule.state.word())
        .bind(to_json("rule filter", &rule.filter)?)
        .bind(to_json("rule actions", &rule.actions)?)
        .bind(rule.after.word())
        .bind(codec::millis(rule.made))
        .bind(rule.reply_days)
        .execute(write.connection())
        .await?;
    crate::owed::owe(write, &rule.account, ServerCopy::Rules).await?;
    write.touch(Areas::RULES);
    Ok(())
}

/// Puts the account's rules in the order given, positions 1, 2, ... A rule of the account that is
/// not named keeps its position. [`StoreError::NotFound`] when one named is not a rule of the
/// account; the caller drops its write then.
pub async fn reorder(
    write: &mut Write,
    account: &AccountId,
    order: &[RuleId],
) -> Result<(), StoreError> {
    for (id, position) in order.iter().zip(1_u32..) {
        let done = sqlx::query(SET_POSITION)
            .bind(position)
            .bind(codec::id_blob(id.as_uuid()))
            .bind(account.as_str())
            .execute(write.connection())
            .await?;
        account::changed(done, "rule")?;
    }
    crate::owed::owe(write, account, ServerCopy::Rules).await?;
    write.touch(Areas::RULES);
    Ok(())
}

/// Enables or disables a rule. [`StoreError::NotFound`] when there is none.
pub async fn set_state(write: &mut Write, id: RuleId, state: RuleState) -> Result<(), StoreError> {
    let done = sqlx::query(SET_STATE)
        .bind(state.word())
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    account::changed(done, "rule")?;
    crate::owed::owe_for_rule(write, codec::id_blob(id.as_uuid())).await?;
    write.touch(Areas::RULES);
    Ok(())
}

/// Removes a rule and who it answered. [`StoreError::NotFound`] when there is none.
pub async fn remove(write: &mut Write, id: RuleId) -> Result<(), StoreError> {
    // While the rule still says whose it is.
    crate::owed::owe_for_rule(write, codec::id_blob(id.as_uuid())).await?;
    let done = sqlx::query(REMOVE)
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    account::changed(done, "rule")?;
    write.touch(Areas::RULES);
    Ok(())
}

/// When `rule` last answered `sender`, if it has. The sender is looked up as
/// `mail_logic::rules::guard::replied_key` writes it.
pub async fn last_reply(
    reads: &mut impl Reads,
    rule: RuleId,
    sender: &str,
) -> Result<Option<Timestamp>, StoreError> {
    let row = sqlx::query(REPLIED_AT)
        .bind(codec::id_blob(rule.as_uuid()))
        .bind(mail_logic::rules::guard::replied_key(sender))
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| {
        codec::instant_from(row.try_get("replied_at")?).map_err(unreadable("rule reply time"))
    })
    .transpose()
}

/// Notes that `rule` answered `sender` at `at`. [`StoreError::Conflict`] when there is no such
/// rule. Whether it may answer is `mail_logic::rules::guard::reply_allowed`'s, asked of
/// [`last_reply`] in the same transaction.
pub async fn record_reply(
    write: &mut Write,
    rule: RuleId,
    sender: &str,
    at: Timestamp,
) -> Result<(), StoreError> {
    sqlx::query(REPLIED_PUT)
        .bind(codec::id_blob(rule.as_uuid()))
        .bind(mail_logic::rules::guard::replied_key(sender))
        .bind(codec::millis(at))
        .execute(write.connection())
        .await?;
    write.touch(Areas::RULES);
    Ok(())
}

/// The account's vacation reply, if one is set.
pub async fn vacation(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Option<Vacation>, StoreError> {
    let row = sqlx::query(VACATION_GET)
        .bind(account.as_str())
        .fetch_optional(reads.connection())
        .await?;
    row.map(|row| from_json("vacation", &row.try_get::<String, _>("vacation")?))
        .transpose()
}

/// Sets the account's vacation reply at `now`, or clears it with `None`. Its server is owed the
/// change in the same transaction ([`crate::owed`]).
pub async fn put_vacation(
    write: &mut Write,
    account: &AccountId,
    vacation: Option<&Vacation>,
    now: Timestamp,
) -> Result<(), StoreError> {
    match vacation {
        None => {
            let removed = sqlx::query(VACATION_REMOVE)
                .bind(account.as_str())
                .execute(write.connection())
                .await?;
            if removed.rows_affected() > 0 {
                crate::owed::owe(write, account, ServerCopy::Reply).await?;
            }
        }
        Some(vacation) => {
            sqlx::query(VACATION_PUT)
                .bind(account.as_str())
                .bind(to_json("vacation", vacation)?)
                .bind(codec::millis(now))
                .execute(write.connection())
                .await?;
            crate::owed::owe(write, account, ServerCopy::Reply).await?;
        }
    }
    write.touch(Areas::RULES);
    Ok(())
}

/// A rule's actions column. An action this build does not know, one a newer build wrote, is left
/// out so that the rule and every other rule still load; saving the rule again drops it.
fn actions_of(text: &str) -> Result<Vec<RuleAction>, StoreError> {
    let stored: Vec<serde_json::Value> = from_json("rule actions", text)?;
    Ok(stored
        .into_iter()
        // An action this build cannot read is skipped on purpose: the rest of the rule still runs.
        .filter_map(|action| serde_json::from_value::<RuleAction>(action).ok())
        .collect())
}

fn rule_of(row: &SqliteRow) -> Result<Rule, StoreError> {
    let what = "rule";
    Ok(Rule {
        id: RuleId::from_uuid(
            codec::id_from(&row.try_get::<Vec<u8>, _>("id")?).map_err(unreadable(what))?,
        ),
        account: codec::account_from(&row.try_get::<String, _>("account")?)
            .map_err(unreadable(what))?,
        name: row.try_get("name")?,
        position: row.try_get("position")?,
        state: RuleState::from_word(&row.try_get::<String, _>("state")?)
            .map_err(unreadable("rule state"))?,
        filter: from_json("rule filter", &row.try_get::<String, _>("filter")?)?,
        actions: actions_of(&row.try_get::<String, _>("actions")?)?,
        after: AfterMatch::from_word(&row.try_get::<String, _>("after")?)
            .map_err(unreadable("rule after-match"))?,
        made: codec::instant_from(row.try_get("made_at")?).map_err(unreadable(what))?,
        reply_days: row.try_get("reply_days")?,
    })
}
