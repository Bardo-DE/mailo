//! "Block sender": a rule that sends one address's mail to Spam, and stops the rules after it.
//!
//! An ordinary [`Rule`], written through the same rows the window's rules page and `mailo rules` use,
//! so it is listed, edited, switched off and put on a Sieve server like any other. Its condition
//! is the whole address (`TextMatch::Exact`), which the Sieve compiler writes as an `address
//! :all :is "from"` test; a substring would also block every address that contains this one.
//!
//! It runs where rules run: on mail as it arrives. Mail already here stays where it is.

use crate::error::CoreError;
use crate::notify::own_addresses;
use crate::rules::RuleError;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::EmailAddress;
use mail_domain::{AfterMatch, Rule, RuleAction, RuleId, RuleState, ThreadId};
use mail_logic::rules::block::Blocked;
use mail_logic::rules::block::{blocks, condition, newest_outside};
use mail_store::{Store, StoreError};

/// The address to block for a conversation: the sender of its newest message that is not one of
/// the user's own addresses (an account's, or an identity's), since a conversation's last word is
/// often their own and blocking that would send their own mail to Spam. `None` when every
/// message is theirs, and then there is no one to block.
pub async fn who_to_block(
    store: &Store,
    thread: ThreadId,
) -> Result<Option<EmailAddress>, CoreError> {
    let mut read = store.read().await?;
    let own = own_addresses(&mut read).await?;
    let (_, messages) = crate::read::conversation(&mut read, thread)
        .await?
        .ok_or(StoreError::NotFound { what: "thread" })?;
    let senders: Vec<_> = messages
        .into_iter()
        // A message with no sender has no one to block.
        .filter_map(|message| message.from.map(|from| (message.date, from.email)))
        .collect();
    Ok(newest_outside(senders, &own))
}

/// Block `email` on `account`: one rule, first in the order so no earlier rule files the mail
/// somewhere else or stops the rules before it is reached. Blocking an address already blocked
/// writes nothing.
pub async fn block(store: &Store, account: AccountId, email: &str) -> Result<Blocked, CoreError> {
    let email = email.trim();
    if email.is_empty() || !email.contains('@') {
        return Err(CoreError::from(RuleError::NotAnAddressToBlock(
            email.to_owned(),
        )));
    }
    let mut write = store.write().await?;
    let existing = mail_store::rule::list(&mut write, &account).await?;
    if let Some(rule) = existing.iter().find(|rule| blocks(rule, email)) {
        return Ok(Blocked::Already(rule.clone()));
    }
    // Names are unique on an account; a rule the user already called this keeps its name.
    let base = format!("Block {email}");
    let name = std::iter::once(base.clone())
        .chain((2..).map(|n| format!("{base} ({n})")))
        .find(|name| existing.iter().all(|rule| &rule.name != name))
        .unwrap_or(base); // `find` over an endless chain only ends by finding one.
    // Before every other rule. Positions start at 1 from the window and the command line, so
    // this is 0; blocks share it and run in name order, which between blocks does not matter.
    let position = existing
        .iter()
        .map(|rule| rule.position)
        .min()
        .map_or(1, |first| first.saturating_sub(1));
    let rule = Rule {
        id: RuleId::generate(),
        account,
        name,
        position,
        state: RuleState::Enabled,
        filter: condition(email),
        actions: vec![RuleAction::Spam],
        after: AfterMatch::Stop,
        made: Timestamp::now(),
        reply_days: mail_domain::rule::DEFAULT_REPLY_DAYS,
    };
    mail_store::rule::put(&mut write, &rule).await?;
    write.commit().await?;
    Ok(Blocked::Made(rule))
}
