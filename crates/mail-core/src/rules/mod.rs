//! `mailo rules`: what to do with mail as it arrives.
//!
//! A rule's condition is written in the search language — `from:bank.example subject:statement`
//! means here what it means in `mailo search` — and its actions are flags. Rules run on each
//! sync over mail that arrived in the inbox (`crate::arrival`), and on demand
//! with `rules run`. Where the account's server takes Sieve, `mailo sieve push` puts the ones
//! it can run there too; see [`server`].

use crate::account::AccountError;
use mail_logic::rules::ListedRule;

pub mod block;
pub mod guard;
pub mod manage;
pub mod server;
pub mod speak;

use crate::error::CoreError;
use jiff::Timestamp;
use mail_domain::{AfterMatch, Filter, LabelId, Rule, RuleAction, RuleId, RuleState};
use mail_logic::accounts::Accounts;
use mail_store::{SqliteStore, Store};

/// What `mailo rules …` asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesCmd {
    /// Every rule, on one account or on all of them.
    List { account: Option<String> },
    Add {
        name: String,
        account: Option<String>,
        /// The condition, in the search language, as typed.
        query: String,
        actions: Vec<RuleAction>,
        after: AfterMatch,
    },
    Remove {
        name: String,
        account: Option<String>,
    },
    Set {
        name: String,
        account: Option<String>,
        state: RuleState,
    },
    /// Run one rule over the mail already here, or in one folder.
    Run {
        name: String,
        account: Option<String>,
        /// The folder's path, to run over that folder alone.
        folder: Option<String>,
        batch: u32,
    },
}

/// The one account a command means: the one named, or the only one there is.
pub(crate) fn pick(
    accounts: &Accounts,
    named: Option<&str>,
) -> Result<mail_logic::accounts::Configured, CoreError> {
    let mut accounts = crate::sync::connected(accounts);
    match named {
        Some(address) => {
            let at = accounts
                .iter()
                .position(|a| a.address.eq_ignore_ascii_case(address))
                .ok_or_else(|| {
                    CoreError::from(AccountError::Unknown {
                        address: address.to_owned(),
                        known: Vec::new(),
                    })
                })?;
            Ok(accounts.swap_remove(at))
        }
        None => match accounts.len() {
            1 => Ok(accounts.remove(0)),
            0 => Err(CoreError::from(AccountError::NoAccounts)),
            _ => Err(CoreError::from(AccountError::NotNamed)),
        },
    }
}

/// An account's rules, in the order they run.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountRules {
    pub address: String,
    pub rules: Vec<ListedRule>,
}

/// How far a `Run` has got: one batch of conversations looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunProgress {
    pub examined: usize,
    pub matched: usize,
}

/// What a rules command did.
#[derive(Debug, Clone, PartialEq)]
pub enum RulesDone {
    /// The accounts that have rules; none at all when no account has any.
    Listed(Vec<AccountRules>),
    Added {
        name: String,
        address: String,
        /// Whether the account's server takes Sieve, so the rule could also run there.
        server_can_run: bool,
    },
    Removed {
        name: String,
        address: String,
    },
    Set {
        name: String,
        state: RuleState,
    },
    Ran {
        name: String,
        examined: usize,
        matched: usize,
        /// Changes queued for the server.
        queued: usize,
    },
}

/// Run a rules command. `progress` hears of each batch a `Run` looks at, as it goes.
pub fn run(
    store: &SqliteStore,
    accounts: &Accounts,
    command: &RulesCmd,
    now: Timestamp,
    progress: &mut dyn FnMut(RunProgress),
) -> Result<RulesDone, CoreError> {
    match command {
        RulesCmd::List { account } => {
            let accounts = match account {
                Some(_) => vec![pick(accounts, account.as_deref())?],
                None => crate::sync::connected(accounts),
            };
            let mut listed = Vec::new();
            for account in accounts {
                let rules = store.rules(account.id.clone())?;
                if rules.is_empty() {
                    continue;
                }
                let labels = store.labels(account.id)?;
                let label = |id: LabelId| {
                    labels
                        .iter()
                        .find(|l| l.id == id)
                        .map(|l| l.name.clone())
                        .unwrap_or_else(|| "(deleted)".to_owned())
                };
                listed.push(AccountRules {
                    address: account.address,
                    rules: rules
                        .into_iter()
                        .map(|rule| ListedRule {
                            condition: mail_logic::query::condition(&rule.filter, &label),
                            rule,
                        })
                        .collect(),
                });
            }
            Ok(RulesDone::Listed(listed))
        }
        RulesCmd::Add {
            name,
            account,
            query,
            actions,
            after,
        } => {
            let account = pick(accounts, account.as_deref())?;
            let index: Vec<(String, LabelId)> = store
                .labels(account.id.clone())?
                .into_iter()
                .map(|l| (l.name, l.id))
                .collect();
            let named = mail_logic::query::named(&index);
            let filter =
                mail_logic::query::parse_with(query, &jiff::tz::TimeZone::system(), &named);
            let position = store
                .rules(account.id.clone())?
                .iter()
                .map(|r| r.position + 1)
                .max()
                .unwrap_or(1);
            let rule = Rule {
                id: RuleId::generate(),
                account: account.id,
                name: name.clone(),
                position,
                state: RuleState::Enabled,
                filter,
                actions: actions.clone(),
                after: *after,
                made: Timestamp::now(),
                reply_days: mail_domain::rule::DEFAULT_REPLY_DAYS,
            };
            store.put_rule(&rule)?;
            Ok(RulesDone::Added {
                name: name.clone(),
                server_can_run: mail_proto::sieve::endpoint(&account.plan).is_ok(),
                address: account.address,
            })
        }
        RulesCmd::Remove { name, account } => {
            let (account, rule) = named_rule(store, accounts, name, account.as_deref())?;
            store.delete_rule(rule.id)?;
            Ok(RulesDone::Removed {
                name: name.clone(),
                address: account.address,
            })
        }
        RulesCmd::Set {
            name,
            account,
            state,
        } => {
            let (_, rule) = named_rule(store, accounts, name, account.as_deref())?;
            store.put_rule(&Rule {
                state: *state,
                ..rule
            })?;
            Ok(RulesDone::Set {
                name: name.clone(),
                state: *state,
            })
        }
        RulesCmd::Run {
            name,
            account,
            folder,
            batch,
        } => {
            let (account, rule) = named_rule(store, accounts, name, account.as_deref())?;
            let within = folder.as_ref().map_or(Filter::All, |path| {
                Filter::InFolder(mail_domain::MailboxRef {
                    account: account.id.clone(),
                    path: path.clone(),
                })
            });
            let caps = crate::act::caps_here(store, account.id.clone(), now);
            let ran = crate::arrival::run_now(
                store,
                accounts.has_server(&account.id),
                &caps,
                &rule,
                &within,
                *batch,
                now,
                &mut |b| {
                    progress(RunProgress {
                        examined: b.examined,
                        matched: b.acted.len(),
                    });
                },
            )?;
            Ok(RulesDone::Ran {
                name: name.clone(),
                examined: ran.examined,
                matched: ran.acted.len(),
                queued: ran.queued,
            })
        }
    }
}

fn named_rule(
    store: &SqliteStore,
    accounts: &Accounts,
    name: &str,
    account: Option<&str>,
) -> Result<(mail_logic::accounts::Configured, Rule), CoreError> {
    let account = pick(accounts, account)?;
    let rule = store
        .rules(account.id.clone())?
        .into_iter()
        .find(|r| r.name == name)
        .ok_or_else(|| {
            CoreError::from(RuleError::NoRuleNamed {
                name: name.to_owned(),
                address: account.address.clone(),
            })
        })?;
    Ok((account, rule))
}

/// Why a rule, or a filter on the server, could not be made or changed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RuleError {
    #[error("no rule {name:?} on {address}")]
    NoRuleNamed { name: String, address: String },
    /// A range of dates that ends before it begins.
    #[error("the end of the range is before its start")]
    EndBeforeStart,
    /// An account has no ManageSieve server to speak to, and the reason why.
    #[error("{address}: {why}")]
    NoSieve {
        address: String,
        why: mail_proto::sieve::NoSieve,
    },
    /// A reply template was named and the account has none like it.
    #[error("no template {0:?}")]
    NoTemplate(String),
    #[error("the server answered a status request with something else")]
    StatusExpected,
    #[error("{0:?} is not an address to block")]
    NotAnAddressToBlock(String),
}

#[cfg(test)]
mod tests;
