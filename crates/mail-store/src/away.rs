//! A vacation reply switched off here that the account's server has not been told of: the table
//! `vacation_off`. [`crate::rule::put_vacation`] sets it when it removes a reply and clears it
//! when it keeps one; a push that reached the server clears it with [`off_sent`].

use mail_domain::AccountId;

use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

#[cfg(test)]
mod tests;

const PUT: &str = include_str!("../sql/away/off_put.sql");
const GET: &str = include_str!("../sql/away/off_get.sql");
const REMOVE: &str = include_str!("../sql/away/off_remove.sql");

/// Whether the account's server may still be sending a reply that is off here.
pub async fn off_unsent(reads: &mut impl Reads, account: &AccountId) -> Result<bool, StoreError> {
    let row = sqlx::query(GET)
        .bind(account.as_str())
        .fetch_optional(reads.connection())
        .await?;
    Ok(row.is_some())
}

/// Notes that the account's server now sends no reply of this client's.
pub async fn off_sent(write: &mut Write, account: &AccountId) -> Result<(), StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    if done.rows_affected() > 0 {
        write.touch(Areas::RULES);
    }
    Ok(())
}

/// Notes that the account's reply was switched off and its server not yet told.
pub(crate) async fn off_pending(write: &mut Write, account: &AccountId) -> Result<(), StoreError> {
    sqlx::query(PUT)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    Ok(())
}
