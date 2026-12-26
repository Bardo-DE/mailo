//! Managing an account's rules from the window rather than a command: listed, written, moved,
//! switched, deleted, and run over the mail already here.
//!
//! What `mailo rules` does, asked a function at a time. Every refusal is a value ([`SaveError`],
//! [`ConditionError`]) for a front end to word; nothing here prints or phrases.

use mail_logic::rules::manage::{Draft, Sending, Step};

use super::ListedRule;
use crate::error::CoreError;
use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{AfterMatch, Filter, LabelId, Rule, RuleAction, RuleId, RuleState};
use mail_logic::rules::condition::{ConditionError, read_condition};
use mail_store::{Reads, Store, StoreError};

/// How many conversations "Run on existing mail" takes at a time: `mailo rules run`'s batch.
pub const BATCH: u32 = 200;

/// Why a draft was not kept.
#[derive(Debug)]
pub enum SaveError {
    NoName,
    /// Another rule of the account has this name.
    Taken {
        name: String,
    },
    Condition(ConditionError),
    /// It does nothing: no action, and no stop.
    NoAction,
    Store(CoreError),
}

impl From<CoreError> for SaveError {
    fn from(error: CoreError) -> Self {
        SaveError::Store(error)
    }
}

/// The account's labels by name, which `label:` in a condition resolves against.
pub async fn labels(store: &Store, account: AccountId) -> Vec<(String, LabelId)> {
    let read = async {
        let mut read = store.read().await?;
        labels_in(&mut read, &account).await
    };
    read.await
        .or_log_default("the account's labels could not be read")
}

/// [`labels`], in the transaction the caller holds.
async fn labels_in(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<(String, LabelId)>, StoreError> {
    Ok(mail_store::label::list(reads, account)
        .await?
        .into_iter()
        .map(|label| (label.name, label.id))
        .collect())
}

/// Whether applying the rules to `threads` could send mail: an enabled rule on one of their
/// accounts replies or forwards. What a front end asks about before it applies them.
pub async fn would_send(store: &Store, threads: &[mail_domain::ThreadId]) -> bool {
    let read = async {
        let mut read = store.read().await?;
        let mut summaries = Vec::with_capacity(threads.len());
        for thread in threads {
            summaries.push(crate::read::summary(&mut read, *thread).await);
        }
        let accounts: Vec<AccountId> = summaries
            .into_iter()
            // A conversation that cannot be read, said in the log, has no account to ask about.
            .filter_map(|summary| summary.or_log("a conversation could not be read").flatten())
            .map(|summary| summary.account)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut sending = Vec::with_capacity(accounts.len());
        for account in &accounts {
            sending.push(mail_store::rule::list(&mut read, account).await?);
        }
        Ok::<_, StoreError>(sending.iter().any(|rules| {
            mail_domain::rule::ordered(rules).iter().any(|rule| {
                rule.actions
                    .iter()
                    .any(|a| matches!(a, RuleAction::Reply(_) | RuleAction::Forward(_)))
            })
        }))
    };
    read.await
        .or_log_default("the account's rules could not be read")
}

/// Run each account's rules over the messages of `threads`, as if they had just arrived: Mail's
/// Apply Rules. Forwards and replies are queued, unless `sending` is [`Sending::No`]; a notification is not raised, the person
/// being there. Returns how many messages a rule acted on.
pub async fn apply_to(
    store: &Store,
    threads: &[mail_domain::ThreadId],
    sending: Sending,
    now: Timestamp,
) -> Result<usize, CoreError> {
    let mut read = store.read().await?;
    let mut loaded = Vec::with_capacity(threads.len());
    for thread in threads {
        loaded.push(crate::read::thread(&mut read, *thread).await?);
    }
    let by_account: Vec<(AccountId, Vec<mail_domain::MessageId>)> = loaded
        .into_iter()
        .flatten()
        .fold(Vec::new(), |mut by_account, thread| {
            let account = thread.summary.account.clone();
            match by_account.iter_mut().find(|(seen, _)| *seen == account) {
                Some((_, ids)) => ids.extend(thread.messages.iter().copied()),
                None => by_account.push((account, thread.messages.clone())),
            }
            by_account
        });
    let accounts = crate::gather::acting_accounts(&mut read).await?;
    drop(read);
    let speaking = match sending {
        Sending::Yes => mail_logic::arrival::Speaking::Yes,
        Sending::No => mail_logic::arrival::Speaking::No,
    };
    let mut acted = 0;
    for (account, ids) in by_account {
        // The rules are applied and committed before what they ask of the client is carried out,
        // which writes drafts of its own.
        let mut write = store.write().await?;
        let caps = crate::act::caps_here(&mut write, &account, now).await?;
        let ran = crate::arrival::apply_to(
            &mut write,
            &account,
            accounts.has_server(&account),
            &caps,
            &ids,
            speaking,
            now,
        )
        .await?;
        write.commit().await?;
        acted += ran.acted.len();
        super::speak::carry_out(
            store,
            &ran.effects,
            mail_logic::rules::guard::Occasion::Asked,
            now,
        )
        .await;
    }
    Ok(acted)
}

/// The names of the account's templates, which a rule's reply names.
pub async fn templates(store: &Store, account: AccountId) -> Vec<String> {
    let read = async {
        let mut read = store.read().await?;
        mail_store::draft::templates(&mut read, &account).await
    };
    read.await
        .or_log_default("the account's templates could not be read")
        .into_iter()
        .map(|template| template.name)
        .collect()
}

/// A label's name, for writing a condition back; one since deleted says so.
fn name_of(index: &[(String, LabelId)]) -> impl Fn(LabelId) -> String + '_ {
    move |id| {
        index
            .iter()
            .find(|(_, known)| *known == id)
            .map(|(name, _)| name.clone())
            .unwrap_or_else(|| "(deleted)".to_owned())
    }
}

/// The account's rules in the order they run: by position, then by name.
pub async fn listed(store: &Store, account: AccountId) -> Result<Vec<ListedRule>, CoreError> {
    let mut read = store.read().await?;
    Ok(listed_in(&mut read, &account).await?)
}

/// [`listed`], in the transaction the caller holds.
async fn listed_in(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<ListedRule>, StoreError> {
    let index = labels_in(reads, account).await?;
    let name = name_of(&index);
    // The store lists them by position, then by name.
    Ok(mail_store::rule::list(reads, account)
        .await?
        .into_iter()
        .map(|rule| ListedRule {
            condition: mail_logic::query::condition(&rule.filter, &name),
            rule,
        })
        .collect())
}

/// How many conversations on the account match `filter` now.
pub async fn matching(
    store: &Store,
    account: AccountId,
    filter: Filter,
    now: Timestamp,
) -> Result<u64, CoreError> {
    let mut read = store.read().await?;
    Ok(count(
        &mut read,
        &Filter::And(vec![Filter::Account(account), filter]),
        now,
    )
    .await?)
}

/// How many conversations `filter` fits anywhere.
async fn count(reads: &mut impl Reads, filter: &Filter, now: Timestamp) -> Result<u64, StoreError> {
    mail_store::filter::count(
        reads,
        filter,
        &mail_store::thread::Scope {
            account: None,
            place: mail_store::thread::Place::Everywhere,
        },
        now,
    )
    .await
}

/// Keep `draft` as a rule on `account`, or say why not. A new rule goes last and starts on; an
/// edited one keeps its place and its switch.
pub async fn save(
    store: &Store,
    account: AccountId,
    draft: &Draft,
    zone: &jiff::tz::TimeZone,
) -> Result<Rule, SaveError> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(SaveError::NoName);
    }
    let mut write = store.write().await.map_err(CoreError::from)?;
    let existing = mail_store::rule::list(&mut write, &account)
        .await
        .map_err(CoreError::from)?;
    if existing
        .iter()
        .any(|rule| rule.name == name && Some(rule.id) != draft.id)
    {
        return Err(SaveError::Taken {
            name: name.to_owned(),
        });
    }
    let index = labels_in(&mut write, &account)
        .await
        .map_err(CoreError::from)?;
    let filter = read_condition(&draft.query, &index, zone).map_err(SaveError::Condition)?;
    if draft.actions.is_empty() && draft.after == AfterMatch::Continue {
        return Err(SaveError::NoAction);
    }
    let kept = draft
        .id
        .and_then(|id| existing.iter().find(|rule| rule.id == id));
    let (id, position, state) = match kept {
        Some(rule) => (rule.id, rule.position, rule.state),
        None => (
            RuleId::generate(),
            existing.iter().map(|r| r.position + 1).max().unwrap_or(1),
            RuleState::Enabled,
        ),
    };
    // A rule counts from when it first sent mail: an edit that adds a Reply or a Forward it
    // did not have starts that count again, so it never sends what arrived before.
    let sends = |actions: &[RuleAction]| {
        actions
            .iter()
            .filter(|a| matches!(a, RuleAction::Reply(_) | RuleAction::Forward(_)))
            .cloned()
            .collect::<Vec<_>>()
    };
    let made = match kept {
        Some(rule)
            if sends(&draft.actions)
                .iter()
                .all(|a| sends(&rule.actions).contains(a)) =>
        {
            rule.made
        }
        _ => Timestamp::now(),
    };
    let rule = Rule {
        id,
        account,
        name: name.to_owned(),
        position,
        state,
        filter,
        actions: draft.actions.clone(),
        after: draft.after,
        made,
        reply_days: draft.reply_days.max(1),
    };
    mail_store::rule::put(&mut write, &rule)
        .await
        .map_err(CoreError::from)?;
    write.commit().await.map_err(CoreError::from)?;
    Ok(rule)
}

/// Move the rule `id` one place up or down, and number the account's rules 1, 2, 3… again.
pub async fn reorder(
    store: &Store,
    account: AccountId,
    id: RuleId,
    step: Step,
) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    let mut order: Vec<RuleId> = mail_store::rule::list(&mut write, &account)
        .await?
        .into_iter()
        .map(|rule| rule.id)
        .collect();
    let Some(at) = order.iter().position(|rule| *rule == id) else {
        return Ok(());
    };
    let to = match step {
        Step::Up => at.checked_sub(1),
        Step::Down => Some(at + 1).filter(|to| *to < order.len()),
    };
    let Some(to) = to else {
        return Ok(());
    };
    order.swap(at, to);
    mail_store::rule::reorder(&mut write, &account, &order).await?;
    write.commit().await?;
    Ok(())
}

/// Turn a rule on or off. Off, it is kept and skipped, here and in the server's script.
pub async fn switch(store: &Store, rule: &Rule, state: RuleState) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    mail_store::rule::set_state(&mut write, rule.id, state).await?;
    write.commit().await?;
    Ok(())
}

/// Forget a rule.
pub async fn delete(store: &Store, rule: &Rule) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    mail_store::rule::remove(&mut write, rule.id).await?;
    write.commit().await?;
    Ok(())
}

/// Put back a rule [`delete`] forgot, as it was: its id, its place and its switch. The undo of a
/// delete.
pub async fn restore(store: &Store, rule: &Rule) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    mail_store::rule::put(&mut write, rule).await?;
    write.commit().await?;
    Ok(())
}

/// The conversations "Run on existing mail" goes through: every one on the account.
pub async fn conversations(store: &Store, account: AccountId, now: Timestamp) -> usize {
    let counted = async {
        let mut read = store.read().await?;
        count(&mut read, &Filter::Account(account), now).await
    };
    counted
        .await
        .or_log("the account's conversations could not be counted")
        // a count too large for a `usize` is not a count
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
}

/// Run `rule` over the mail already here, as `mailo rules run` does, reporting how many
/// conversations it has been through.
///
/// A switched-off rule runs too: asking is the switch. It takes as long as the mail it goes
/// over, so the window calls it off the thread that draws.
pub async fn run(
    store: &Store,
    rule: &Rule,
    now: Timestamp,
    report: &(dyn Fn(usize) + Sync),
) -> Result<crate::arrival::Arrived, CoreError> {
    let (caps, accounts) = {
        let mut read = store.read().await?;
        (
            crate::act::caps_here(&mut read, &rule.account, now).await?,
            crate::gather::acting_accounts(&mut read).await?,
        )
    };
    let has_server = accounts.has_server(&rule.account);
    let total = conversations(store, rule.account.clone(), now).await;
    let mut pages = 0usize;
    crate::arrival::run_now(
        store,
        has_server,
        &caps,
        rule,
        &Filter::All,
        BATCH,
        now,
        &mut |_| {
            pages += 1;
            report((pages * BATCH as usize).min(total));
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support_tests::account;

    /// A store with the one account the rules belong to.
    async fn seeded() -> (tempfile::TempDir, Store) {
        let (dir, store) = mail_store::testing::open().await;
        mail_store::testing::add(&store, &account(), "me@example.test").await;
        (dir, store)
    }

    /// The rules the store keeps for `account`.
    async fn kept(store: &Store, account: &AccountId) -> Vec<Rule> {
        let mut read = store.read().await.unwrap();
        mail_store::rule::list(&mut read, account).await.unwrap()
    }

    fn draft(name: &str, query: &str, actions: Vec<RuleAction>) -> Draft {
        Draft {
            name: name.to_owned(),
            query: query.to_owned(),
            actions,
            ..Draft::blank()
        }
    }

    #[tokio::test]
    async fn a_draft_is_refused_for_its_name_its_condition_or_its_idleness_and_nothing_is_kept() {
        let (_dir, store) = seeded().await;
        let account = account();
        let refused = async |draft: &Draft| {
            save(&store, account.clone(), draft, &jiff::tz::TimeZone::UTC)
                .await
                .unwrap_err()
        };
        assert!(matches!(
            refused(&draft(" ", "from:a", vec![RuleAction::Star])).await,
            SaveError::NoName
        ));
        assert!(matches!(
            refused(&draft("Idle", "from:a", Vec::new())).await,
            SaveError::NoAction
        ));
        assert!(matches!(
            refused(&draft("Bad", "frm:a", vec![RuleAction::Star])).await,
            SaveError::Condition(ConditionError::UnknownField { .. })
        ));
        assert!(kept(&store, &account).await.is_empty());

        save(
            &store,
            account.clone(),
            &draft("Twice", "from:a", vec![RuleAction::Star]),
            &jiff::tz::TimeZone::UTC,
        )
        .await
        .unwrap();
        assert!(matches!(
            refused(&draft("Twice", "from:b", vec![RuleAction::Star])).await,
            SaveError::Taken { name } if name == "Twice"
        ));
        assert_eq!(kept(&store, &account).await.len(), 1);
    }

    #[tokio::test]
    async fn rules_are_listed_in_order_moved_edited_switched_and_forgotten() {
        let (_dir, store) = seeded().await;
        let account = account();
        let make = async |name: &str, query: &str| {
            save(
                &store,
                account.clone(),
                &draft(name, query, vec![RuleAction::Archive]),
                &jiff::tz::TimeZone::UTC,
            )
            .await
            .unwrap()
        };
        let names = async || -> Vec<String> {
            listed(&store, account.clone())
                .await
                .unwrap()
                .into_iter()
                .map(|l| l.rule.name)
                .collect()
        };
        let bills = make(" Bills ", "  from:bank.example   subject:statement ").await;
        let news = make("News", "from:news@example.com").await;
        assert_eq!(names().await, ["Bills", "News"]);
        assert!(
            bills.position < news.position,
            "a new rule does not go last"
        );

        reorder(&store, account.clone(), news.id, Step::Up)
            .await
            .unwrap();
        assert_eq!(names().await, ["News", "Bills"]);
        reorder(&store, account.clone(), news.id, Step::Up)
            .await
            .unwrap();
        assert_eq!(names().await, ["News", "Bills"], "at the top already");

        // Edited, it keeps its place and its id, and reads back as the search language writes it.
        let listed_now = listed(&store, account.clone()).await.unwrap();
        let mut edit = Draft::of(&listed_now[1]);
        assert_eq!(edit.query, "from:bank.example subject:statement");
        edit.query = "from:bank.example".to_owned();
        let edited = save(&store, account.clone(), &edit, &jiff::tz::TimeZone::UTC)
            .await
            .unwrap();
        assert_eq!((edited.id, edited.position), (bills.id, 2));

        switch(&store, &edited, RuleState::Disabled).await.unwrap();
        let off = kept(&store, &account)
            .await
            .into_iter()
            .find(|r| r.id == bills.id)
            .unwrap();
        assert_eq!(off.state, RuleState::Disabled);

        delete(&store, &news).await.unwrap();
        assert_eq!(names().await, ["Bills"]);
    }
}
