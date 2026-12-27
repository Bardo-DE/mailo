//! Every question the Rules sheet asks and every rule it writes, as functions of a client.
//!
//! What `mailo rules` does, reached from the window: the same `Rule` rows, the condition in the
//! same search language (`mail_core::client::query`), and the same `mail_core::client::rules::run_now`. The
//! doing is `mail_core::client::rules::manage`; this is the words the sheet says about it. The sheet only
//! draws what these answer, so the tests drive these and not the markup.

use mail_core::client::Client;
use mail_core::client::rules::manage::{self, ConditionError, SaveError};
use mail_domain::AccountId;
use mail_domain::{AfterMatch, Filter, LabelId, Rule, RuleId, RuleState};

use mail_ui_kit::files::work::{grouped, messages};
use mail_ui_kit::remedy::plainly;
use mail_ui_model::copy;

pub use mail_core::client::rules::manage::{Draft, Step};

/// The search words a rule's condition may use, as the refusal lists them.
const KNOWN: &str = "from:, to:, cc:, subject:, is:, in:, has:, label:, before:, after:, \
                     larger:, smaller:, newer_than: and older_than:";

/// One rule as the sheet lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub rule: Rule,
    /// Its condition, written back in the search language.
    pub when: String,
    /// What it does, in words.
    pub does: String,
}

/// The account's rules in the order they run: by position, then by name.
pub async fn listed(client: &Client, account: AccountId) -> Result<Vec<Listed>, String> {
    let rules = client
        .rules_manage()
        .listed(account)
        .await
        .map_err(|why| plainly(copy::errors::NOT_READ_HERE, why))?;
    Ok(rules
        .into_iter()
        .map(|listed| Listed {
            when: listed.condition,
            does: does(&listed.rule),
            rule: listed.rule,
        })
        .collect())
}

/// How many conversations on the account match `filter` now: what applying a rule to the mail
/// already here would go through. `None` when they could not be counted.
pub async fn matching(
    client: &Client,
    account: AccountId,
    filter: Filter,
    now: jiff::Timestamp,
) -> Option<usize> {
    client
        .rules_manage()
        .matching(account, filter, now)
        .await
        // A count that could not be read is no count, as the doc says.
        .ok()
        .and_then(|n| usize::try_from(n).ok())
}

/// Apply the rules to the messages of `threads`, and say what they did.
pub async fn apply_to(
    client: &Client,
    threads: &[mail_domain::ThreadId],
    sending: mail_core::client::rules::manage::Sending,
    now: jiff::Timestamp,
) -> String {
    match client.rules_manage().apply_to(threads, sending, now).await {
        Ok(acted) => copy::status::rules_applied(acted),
        Err(why) => copy::status::rules_not_applied(&why.to_string()),
    }
}

/// Everything a rule does, in one line.
pub fn does(rule: &Rule) -> String {
    let mut parts: Vec<String> = rule.actions.iter().map(copy::menus::rule_action).collect();
    if rule.after == AfterMatch::Stop {
        parts.push("then no later rule".to_owned());
    }
    if parts.is_empty() {
        "Nothing".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// The condition `text` means, or why a rule cannot use it, in words.
pub fn read_condition(
    text: &str,
    labels: &[(String, LabelId)],
    zone: &jiff::tz::TimeZone,
) -> Result<Filter, String> {
    manage::read_condition(text, labels, zone).map_err(|why| refusal(&why))
}

/// Why a condition is refused, as the sheet says it.
fn refusal(why: &ConditionError) -> String {
    match why {
        ConditionError::Blank => "Add a condition, like from:news@example.com".to_owned(),
        ConditionError::NoValue { field } => format!("“{field}:” needs something after the colon."),
        ConditionError::NotADate { word, field } => {
            format!("“{word}” needs a date, like {field}:2026-10-08.")
        }
        ConditionError::NoLabel { value } => format!("No label “{value}” on this account."),
        ConditionError::BadIs => {
            "is: takes unread, read, starred, unstarred, pinned, snoozed or list.".to_owned()
        }
        ConditionError::BadIn => {
            "in: takes inbox, archive, sent, drafts, spam or trash.".to_owned()
        }
        ConditionError::BadHas => "has: takes attachment.".to_owned(),
        ConditionError::UnknownField { field } => {
            format!("Rules don’t know “{field}:”. They know {KNOWN}.")
        }
    }
}

/// Keep `draft` as a rule on `account`, or say why not.
pub async fn save(
    client: &Client,
    account: AccountId,
    draft: &Draft,
    zone: &jiff::tz::TimeZone,
) -> Result<Rule, String> {
    client
        .rules_manage()
        .save(account, draft, zone)
        .await
        .map_err(|why| match why {
            SaveError::NoName => "A rule needs a name.".to_owned(),
            SaveError::Taken { name } => format!("A rule called “{name}” already exists."),
            SaveError::Condition(why) => refusal(&why),
            SaveError::NoAction => "Add an action.".to_owned(),
            SaveError::Store(why) => plainly(copy::errors::NOT_KEPT_HERE, why),
        })
}

/// Move the rule `id` one place up or down, and number the account's rules 1, 2, 3… again.
pub async fn reorder(
    client: &Client,
    account: AccountId,
    id: RuleId,
    step: Step,
) -> Result<(), String> {
    client
        .rules_manage()
        .reorder(account, id, step)
        .await
        .map_err(|why| plainly(copy::errors::NOT_KEPT_HERE, why))
}

/// Turn a rule on or off. Off, it is kept and skipped, here and in the server's script.
pub async fn switch(client: &Client, rule: &Rule, state: RuleState) -> Result<(), String> {
    client
        .rules_manage()
        .switch(rule, state)
        .await
        .map_err(|why| plainly(copy::errors::NOT_KEPT_HERE, why))
}

/// Forget a rule, returning what the toast says.
pub async fn delete(client: &Client, rule: &Rule) -> Result<String, String> {
    client
        .rules_manage()
        .delete(rule)
        .await
        .map_err(|why| plainly(copy::errors::NOT_KEPT_HERE, why))?;
    Ok(format!("Deleted the rule “{}”", rule.name))
}

/// Run `rule` over the mail already here, as `mailo rules run` does, reporting how many
/// conversations it has been through, and say what it did.
///
/// A switched-off rule runs too: asking is the switch.
pub async fn run(
    client: &Client,
    rule: &Rule,
    now: jiff::Timestamp,
    report: impl Fn(usize) + Send + Sync + 'static,
) -> Result<String, String> {
    let ran = client
        .rules_manage()
        .run(rule, now, report)
        .await
        .map_err(|why| plainly(copy::errors::RULE_STOPPED, why))?;
    let mut said = format!(
        "“{}” looked at {} and acted on {}.",
        rule.name,
        messages(ran.examined),
        grouped(ran.acted.len())
    );
    if ran.queued > 0 {
        said.push_str(&format!(
            " {} for the server go with the next sync.",
            if ran.queued == 1 {
                "1 change".to_owned()
            } else {
                format!("{} changes", grouped(ran.queued))
            }
        ));
    }
    Ok(said)
}
