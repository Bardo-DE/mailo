//! Mail that has arrived and that the junk filter, the rules and the notices have not seen yet: the
//! table `unjudged`. A message is marked in the transaction that stores it and taken in the one that
//! writes what they came to, so a pass that ends between the two leaves it for another.
//!
//! Several passes can be at work on an account at once, a window's and a `mailo watch`'s. Each
//! takes what it stored itself once it has its bodies, and keeps hold of it until then ([`hold`]); of
//! the rest it takes only what nobody has held for longer than a step of a pass takes
//! ([`LEFT_BEHIND`]): taken from under a pass still at work, a message would be
//! judged on its headers alone, and announced by whoever took it or by nobody.

use jiff::{SignedDuration, Timestamp};
use mail_domain::{AccountId, MessageId};
use sqlx::Row as _;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{StoreError, Write};

const MARK: &str = include_str!("../sql/unjudged/mark.sql");
const LIST: &str = include_str!("../sql/unjudged/list.sql");
const CLEAR: &str = include_str!("../sql/unjudged/clear.sql");
const HOLD: &str = include_str!("../sql/unjudged/hold.sql");
const TELL: &str = include_str!("../sql/unjudged/tell.sql");

/// How long after it was stored or last held a message is taken by another pass than the one that
/// stored it, which has then ended without taking it.
pub const LEFT_BEHIND: SignedDuration = SignedDuration::from_mins(30);

/// A message that has arrived and was taken to be judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unjudged {
    pub message: MessageId,
    /// Whether it was announced already, by a pass that could not judge it ([`told`]).
    pub told: bool,
}

/// Marks that `messages`, which `account` holds, have arrived at `now`.
pub async fn mark(
    write: &mut Write,
    account: &AccountId,
    messages: &[MessageId],
    now: Timestamp,
) -> Result<(), StoreError> {
    for message in messages {
        sqlx::query(MARK)
            .bind(codec::id_blob(message.as_uuid()))
            .bind(account.as_str())
            .bind(codec::millis(now))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// Takes what has arrived on `account` and was not taken before, in the order it arrived: `own`,
/// which the caller stored, and what another left behind. The caller acts on it in the same
/// transaction.
pub async fn take(
    write: &mut Write,
    account: &AccountId,
    own: &[MessageId],
    now: Timestamp,
) -> Result<Vec<Unjudged>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(account.as_str())
        .fetch_all(write.connection())
        .await?;
    let mut taken = Vec::new();
    for row in &rows {
        let blob: Vec<u8> = row.try_get("message")?;
        let message = codec::id_from(&blob)
            .map(MessageId::from_uuid)
            .map_err(unreadable("a message that has just arrived"))?;
        let since = codec::instant_from(row.try_get("since")?)
            .map_err(unreadable("when a message arrived"))?;
        if !own.contains(&message) && now.duration_since(since) < LEFT_BEHIND {
            continue;
        }
        sqlx::query(CLEAR)
            .bind(&blob)
            .execute(write.connection())
            .await?;
        taken.push(Unjudged {
            message,
            told: row.try_get("told")?,
        });
    }
    Ok(taken)
}

/// Says at `now` that the pass that stored `messages` is still at work and will take them.
pub async fn hold(
    write: &mut Write,
    messages: &[MessageId],
    now: Timestamp,
) -> Result<(), StoreError> {
    for message in messages {
        sqlx::query(HOLD)
            .bind(codec::millis(now))
            .bind(codec::id_blob(message.as_uuid()))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// Says that `messages` were announced and are still to be judged, so that whoever judges them does
/// not announce them again.
pub async fn told(write: &mut Write, messages: &[MessageId]) -> Result<(), StoreError> {
    for message in messages {
        sqlx::query(TELL)
            .bind(codec::id_blob(message.as_uuid()))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}
