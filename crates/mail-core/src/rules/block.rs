//! "Block sender": the mail of an address, or of everyone at a domain, goes to Spam on every
//! account, those added later too.
//!
//! The list is the store's (`mail_store::blocked`). It is read where rules run, on mail as it
//! arrives, before any rule, and it is written into the Sieve script of each account whose server
//! takes one. Mail already here stays where it is.
//!
//! An account may also hold rules that block one address on it alone
//! ([`mail_logic::rules::block::rule_block`]). They run as rules do, and are listed and removed
//! with the rest.

use crate::error::CoreError;
use crate::notify::own_addresses;
use crate::rules::RuleError;
use jiff::Timestamp;
use mail_domain::EmailAddress;
use mail_domain::{RuleId, SenderPattern, ThreadId};
use mail_logic::rules::block::{
    Blocked, already, covers_own, in_effect, newest_outside, rule_block,
};
use mail_store::{Reads, Store, StoreError};
use std::collections::BTreeMap;

/// One blocked sender, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub sender: SenderPattern,
    pub on: On,
}

/// Which accounts a block acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum On {
    EveryAccount,
    /// By a rule of these accounts alone, as their addresses.
    Accounts(Vec<String>),
}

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

/// The second block offered for `email`: everyone at its domain. `None` where anyone may have an
/// address there, or the person has one of their own.
pub async fn domain_to_block(
    store: &Store,
    email: &EmailAddress,
) -> Result<Option<SenderPattern>, CoreError> {
    let mut read = store.read().await?;
    let own = own_addresses(&mut read).await?;
    Ok(SenderPattern::domain_of(email).filter(|domain| !covers_own(domain, &own)))
}

/// Block `sender` on every account. Refused where it would block the person's own mail; blocking
/// what is blocked everywhere already writes nothing.
pub async fn block(store: &Store, sender: &SenderPattern) -> Result<Blocked, CoreError> {
    let mut write = store.write().await?;
    let own = own_addresses(&mut write).await?;
    if covers_own(sender, &own) {
        return Err(CoreError::from(RuleError::BlocksOwnMail(
            sender.to_string(),
        )));
    }
    let held = mail_store::blocked::list(&mut write).await?;
    if already(&held, sender) {
        return Ok(Blocked::Already(sender.clone()));
    }
    mail_store::blocked::add(&mut write, sender, Timestamp::now()).await?;
    write.commit().await?;
    Ok(Blocked::Made(sender.clone()))
}

/// Take back a [`block`] just made: `sender` leaves the list, and no rule is touched.
pub async fn withdraw(store: &Store, sender: &SenderPattern) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    mail_store::blocked::remove(&mut write, sender).await?;
    write.commit().await?;
    Ok(())
}

/// Stop blocking `sender` anywhere: off the list, and every account's rule that blocks exactly it
/// is deleted. `false` when nothing blocked it.
pub async fn unblock(store: &Store, sender: &SenderPattern) -> Result<Unblocked, CoreError> {
    let mut write = store.write().await?;
    let listed = mail_store::blocked::list(&mut write)
        .await?
        .contains(sender);
    mail_store::blocked::remove(&mut write, sender).await?;
    let mut rules: Vec<RuleId> = Vec::new();
    for account in mail_store::account::list(&mut write).await? {
        rules.extend(
            mail_store::rule::list(&mut write, &account.id)
                .await?
                .iter()
                .filter(|rule| rule_block(rule).as_ref() == Some(sender))
                .map(|rule| rule.id),
        );
    }
    for rule in &rules {
        mail_store::rule::remove(&mut write, *rule).await?;
    }
    write.commit().await?;
    Ok(if listed || !rules.is_empty() {
        Unblocked::Removed
    } else {
        Unblocked::WasNot
    })
}

/// What [`unblock`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unblocked {
    Removed,
    /// Nothing blocked it; nothing was written.
    WasNot,
}

/// Every blocked sender, in order.
pub async fn listed(store: &Store) -> Result<Vec<Listed>, CoreError> {
    let mut read = store.read().await?;
    let everywhere = mail_store::blocked::list(&mut read).await?;
    let mut by_rule: BTreeMap<SenderPattern, Vec<String>> = BTreeMap::new();
    for account in mail_store::account::list(&mut read).await? {
        for rule in mail_store::rule::list(&mut read, &account.id).await? {
            if let Some(sender) = rule_block(&rule)
                && !everywhere.contains(&sender)
            {
                by_rule
                    .entry(sender)
                    .or_default()
                    .push(account.plan.address.clone());
            }
        }
    }
    let mut listed: Vec<Listed> = everywhere
        .into_iter()
        .map(|sender| Listed {
            sender,
            on: On::EveryAccount,
        })
        .chain(by_rule.into_iter().map(|(sender, accounts)| Listed {
            sender,
            on: On::Accounts(accounts),
        }))
        .collect();
    listed.sort_by_key(|entry| entry.sender.to_string());
    Ok(listed)
}

/// The listed senders that act now: what arriving mail and a server's script are held to.
pub async fn acting(reads: &mut impl Reads) -> Result<Vec<SenderPattern>, StoreError> {
    let blocked = mail_store::blocked::list(reads).await?;
    let own = own_addresses(reads).await?;
    Ok(in_effect(blocked, &own))
}
