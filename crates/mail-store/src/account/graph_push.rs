//! Push through a relay for an account that reads through Microsoft Graph. Published as the
//! account.

use jiff::Timestamp;
use mail_domain::AccountId;
use sqlx::Row;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

const GET: &str = include_str!("../../sql/account/graph_push_get.sql");
const RELAY_SET: &str = include_str!("../../sql/account/push_relay_set.sql");
const REGISTERED_SET: &str = include_str!("../../sql/account/push_registered_set.sql");
const SUBSCRIBED_SET: &str = include_str!("../../sql/account/push_subscribed_set.sql");

/// What is held about one account's push: the relay it is set to, and what was set up there and
/// with Graph.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GraphPush {
    /// The relay's base URL, as the person set it. `None` is no push.
    pub relay: Option<String>,
    /// The key registered with a relay, and the relay it was registered with. A key belongs to
    /// one relay: set another, and a new one is registered there.
    pub registered: Option<Registered>,
    /// The subscription Graph sends that relay its notifications under. Only ever beside a key.
    pub subscription: Option<Subscribed>,
}

/// A key a relay knows this account by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    pub relay: String,
    pub key: String,
}

/// A subscription Graph holds for this account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscribed {
    /// Graph's id for it.
    pub id: String,
    /// When Graph ends it, unless it is renewed first.
    pub expires: Timestamp,
}

/// What is held about `account`'s push: the default (no relay, nothing set up) when nothing ever
/// was.
pub async fn graph_push(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<GraphPush, StoreError> {
    let Some(row) = sqlx::query(GET)
        .bind(account.as_str())
        .fetch_optional(reads.connection())
        .await?
    else {
        return Ok(GraphPush::default());
    };
    let registered = match (
        row.try_get::<Option<String>, _>("registered")?,
        row.try_get::<Option<String>, _>("key")?,
    ) {
        (Some(relay), Some(key)) => Some(Registered { relay, key }),
        _ => None,
    };
    let subscription = match (
        &registered,
        row.try_get::<Option<String>, _>("subscription")?,
        row.try_get::<Option<i64>, _>("expires")?,
    ) {
        (Some(_), Some(id), Some(expires)) => Some(Subscribed {
            id,
            expires: codec::instant_from(expires).map_err(unreadable("graph push expiry"))?,
        }),
        _ => None,
    };
    Ok(GraphPush {
        relay: row.try_get("relay")?,
        registered,
        subscription,
    })
}

/// Pushes `account` through the relay at `relay`, or not at all with `None`. What was set up is
/// kept: the next listen finds out whether it still serves. [`StoreError::NotFound`] when there
/// is no such account.
pub async fn set_push_relay(
    write: &mut Write,
    account: &AccountId,
    relay: Option<&str>,
) -> Result<(), StoreError> {
    let done = sqlx::query(RELAY_SET)
        .bind(account.as_str())
        .bind(relay)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    super::changed(done, "account")?;
    write.touch_account(account.clone());
    Ok(())
}

/// `account` was registered with a relay as `registered`. Any subscription made for the key
/// before is forgotten with it. [`StoreError::NotFound`] when there is no such account.
pub async fn push_registered(
    write: &mut Write,
    account: &AccountId,
    registered: &Registered,
) -> Result<(), StoreError> {
    let done = sqlx::query(REGISTERED_SET)
        .bind(account.as_str())
        .bind(&registered.relay)
        .bind(&registered.key)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    super::changed(done, "account")?;
    write.touch_account(account.clone());
    Ok(())
}

/// `account`'s subscription is `subscribed` now, or there is none. [`StoreError::NotFound`] when
/// nothing is held about its push yet.
pub async fn push_subscribed(
    write: &mut Write,
    account: &AccountId,
    subscribed: Option<&Subscribed>,
) -> Result<(), StoreError> {
    let done = sqlx::query(SUBSCRIBED_SET)
        .bind(subscribed.map(|one| one.id.as_str()))
        .bind(subscribed.map(|one| codec::millis(one.expires)))
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    super::changed(done, "graph push")?;
    write.touch_account(account.clone());
    Ok(())
}
