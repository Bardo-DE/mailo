//! Rules and vacation replies. Local rows; the server's copy is a Sieve script built from them.

use super::SqliteStore;
use super::row::{from_time, json, to_json, uuid};
use crate::StoreError;
use crate::changes::Topics;
use account_core::AccountId;
use chrono::{DateTime, Utc};
use mail_domain::id::account_id_from_uuid;
use mail_domain::{Rule, RuleId, Vacation};
use rusqlite::{OptionalExtension, params};

const RULE_COLUMNS: &str =
    "id, account, name, position, state, filter, actions, after, made_at, reply_days";

/// A rule's actions column. An action this build does not know — a rule written by a newer one —
/// is skipped with a log, so that the rule and every other rule still load; the rest of the rule
/// runs, and saving it again drops the action.
fn actions_of(text: &str) -> Result<Vec<mail_domain::RuleAction>, StoreError> {
    let stored: Vec<serde_json::Value> = json("Rule.actions", text)?;
    Ok(stored
        .into_iter()
        .filter_map(
            |action| match serde_json::from_value::<mail_domain::RuleAction>(action) {
                Ok(action) => Some(action),
                Err(why) => {
                    log::warn!(
                        "a rule's action was skipped, as this version does not know it: {why}"
                    );
                    None
                }
            },
        )
        .collect())
}

impl SqliteStore {
    pub(super) fn load_rules(&self, account: AccountId) -> Result<Vec<Rule>, StoreError> {
        // `name` in binary order, as the in-memory store sorts `String`s.
        let sql =
            format!("SELECT {RULE_COLUMNS} FROM rules WHERE account = ?1 ORDER BY position, name");
        let db = self.reader();
        let mut stmt = db.prepare_cached(&sql)?;
        let mut rows = stmt.query(params![account.to_string()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(Rule {
                id: RuleId::from_uuid(uuid("RuleId", &row.get::<_, String>(0)?)?),
                account: account_id_from_uuid(uuid("AccountId", &row.get::<_, String>(1)?)?),
                name: row.get(2)?,
                position: row.get(3)?,
                state: json("RuleState", &row.get::<_, String>(4)?)?,
                filter: json("Rule.filter", &row.get::<_, String>(5)?)?,
                actions: actions_of(&row.get::<_, String>(6)?)?,
                after: json("AfterMatch", &row.get::<_, String>(7)?)?,
                made: super::row::time("Rule.made_at", &row.get::<_, String>(8)?)?,
                reply_days: row.get(9)?,
            });
        }
        Ok(out)
    }

    pub(super) fn write_rule(&self, rule: &Rule) -> Result<(), StoreError> {
        let db = self.touch(Topics::RULES);
        // Asked rather than left to the UNIQUE constraint, so the refusal names the rule instead
        // of quoting SQLite.
        let taken: Option<String> = db
            .query_row(
                "SELECT id FROM rules WHERE account = ?1 AND name = ?2 AND id <> ?3",
                params![rule.account.to_string(), rule.name, rule.id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        if taken.is_some() {
            return Err(StoreError::RuleNameTaken(rule.name.clone()));
        }
        db.execute(
            "INSERT INTO rules (id, account, name, position, state, filter, actions, after,
                                made_at, reply_days)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (id) DO UPDATE SET
                 account = excluded.account, name = excluded.name,
                 position = excluded.position, state = excluded.state,
                 filter = excluded.filter, actions = excluded.actions, after = excluded.after,
                 made_at = excluded.made_at, reply_days = excluded.reply_days",
            params![
                rule.id.to_string(),
                rule.account.to_string(),
                rule.name,
                rule.position,
                to_json("RuleState", &rule.state)?,
                to_json("Rule.filter", &rule.filter)?,
                to_json("Rule.actions", &rule.actions)?,
                to_json("AfterMatch", &rule.after)?,
                from_time(rule.made),
                rule.reply_days,
            ],
        )?;
        Ok(())
    }

    /// Whether `rule` may answer `sender` now, and if so, that it has: one answer to a sender
    /// at most once in `within`. Checked and written together, so two passes cannot both answer.
    pub fn claim_reply(
        &self,
        rule: RuleId,
        sender: &str,
        now: DateTime<Utc>,
        within: chrono::TimeDelta,
    ) -> Result<bool, StoreError> {
        let db = self.touch(Topics::RULES);
        let sender = sender.trim().to_ascii_lowercase();
        let last: Option<String> = db
            .query_row(
                "SELECT replied_at FROM rule_replied WHERE rule = ?1 AND sender = ?2",
                params![rule.to_string(), sender],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(last) = last
            && now < super::row::time("rule_replied.replied_at", &last)? + within
        {
            return Ok(false);
        }
        db.execute(
            "INSERT OR REPLACE INTO rule_replied (rule, sender, replied_at) VALUES (?1, ?2, ?3)",
            params![rule.to_string(), sender, from_time(now)],
        )?;
        Ok(true)
    }

    pub(super) fn remove_rule(&self, id: RuleId) -> Result<(), StoreError> {
        let gone = self
            .touch(Topics::RULES)
            .execute("DELETE FROM rules WHERE id = ?1", params![id.to_string()])?;
        if gone == 0 {
            return Err(StoreError::NoRule(id));
        }
        Ok(())
    }

    pub(super) fn load_vacation(&self, account: AccountId) -> Result<Option<Vacation>, StoreError> {
        let text: Option<String> = self
            .reader()
            .query_row(
                "SELECT vacation FROM vacations WHERE account = ?1",
                params![account.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        text.map(|t| json("Vacation", &t)).transpose()
    }

    pub(super) fn write_vacation(
        &self,
        account: AccountId,
        vacation: Option<&Vacation>,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let db = self.touch(Topics::RULES);
        match vacation {
            None => {
                db.execute(
                    "DELETE FROM vacations WHERE account = ?1",
                    params![account.to_string()],
                )?;
            }
            Some(vacation) => {
                db.execute(
                    "INSERT OR REPLACE INTO vacations (account, vacation, updated_at)
                     VALUES (?1, ?2, ?3)",
                    params![
                        account.to_string(),
                        to_json("Vacation", vacation)?,
                        from_time(now)
                    ],
                )?;
            }
        }
        Ok(())
    }
}
