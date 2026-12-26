//! Mail that has arrived and that the junk filter, the rules and the notices have not seen yet: the
//! table `unjudged`. A message is marked in the transaction that stores it and taken in the one that
//! writes what they came to, so a pass that ends between the two leaves it for the next.

use mail_domain::{AccountId, MessageId};

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{StoreError, Write};

const MARK: &str = include_str!("../sql/unjudged/mark.sql");
const LIST: &str = include_str!("../sql/unjudged/list.sql");
const CLEAR: &str = include_str!("../sql/unjudged/clear.sql");

/// Marks that `messages`, which `account` holds, have just arrived.
pub async fn mark(
    write: &mut Write,
    account: &AccountId,
    messages: &[MessageId],
) -> Result<(), StoreError> {
    for message in messages {
        sqlx::query(MARK)
            .bind(codec::id_blob(message.as_uuid()))
            .bind(account.as_str())
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// Takes what has arrived on `account` and was not taken before, in the order it arrived. The
/// caller acts on it in the same transaction.
pub async fn take(write: &mut Write, account: &AccountId) -> Result<Vec<MessageId>, StoreError> {
    let rows: Vec<Vec<u8>> = sqlx::query_scalar(LIST)
        .bind(account.as_str())
        .fetch_all(write.connection())
        .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query(CLEAR)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    rows.iter()
        .map(|id| codec::id_from(id).map(MessageId::from_uuid))
        .collect::<Result<_, _>>()
        .map_err(unreadable("a message that has just arrived"))
}
