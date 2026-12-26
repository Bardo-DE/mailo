//! Push for an account that reads through Microsoft Graph: the relay it is pushed through, as a
//! setting of the account's.
//!
//! Graph is polled ([`mail_domain::presets::GRAPH_POLL_EVERY`]) unless the account names a relay
//! (`relay/` in the repository, deployed by whoever wants one). With one set, the account is
//! pushed to ([`super::live::pushing`]): its watch registers with the relay, subscribes at Graph
//! and holds a WebSocket to the relay (`crate::runtime::graph::push`), and each alert is a pass.
//! With none, or with the relay unreachable, nothing changes from polling: a watch that cannot
//! connect is lost, and the scheduler polls while it reconnects with its backoff.

use super::Configured;
use crate::account::AccountError;
use crate::error::{CoreError, Logged};
use mail_backends::graph::relay::Relay;
use mail_domain::AccountId;
use mail_store::{Reads, Store};

/// The relay `account` is pushed through, as it was set. `None` when it is polled.
pub async fn relay(reads: &mut impl Reads, account: &AccountId) -> Option<String> {
    mail_store::account::graph_push(reads, account)
        .await
        .or_log("the account's push relay could not be read")
        .and_then(|held| held.relay)
}

/// Push `account` through the relay at `text`, or stop with an empty `text`. The address is
/// checked first (`https://`, or `http://` on this computer's loopback) and stored as it will
/// be used; what was registered with an earlier relay is let go by the next watch. Returns what
/// was stored.
pub async fn set_relay(
    store: &Store,
    account: AccountId,
    text: &str,
) -> Result<Option<String>, CoreError> {
    let text = text.trim();
    let relay = (!text.is_empty()).then(|| Relay::parse(text)).transpose()?;
    let mut write = store.write().await?;
    let stored = mail_store::account::get(&mut write, &account)
        .await?
        .ok_or(AccountError::Gone)?;
    if relay.is_some() && !stored.plan.incoming.caps().relayed {
        return Err(CoreError::from(AccountError::NotRelayed {
            address: stored.plan.address,
        }));
    }
    mail_store::account::set_push_relay(&mut write, &account, relay.as_ref().map(Relay::as_str))
        .await?;
    write.commit().await?;
    Ok(relay.map(|relay| relay.as_str().to_owned()))
}

/// Whether `account` reads through Graph and names a relay to be pushed through.
pub async fn relayed(reads: &mut impl Reads, account: &Configured) -> bool {
    account.plan.incoming.caps().relayed && relay(reads, &account.id).await.is_some()
}
