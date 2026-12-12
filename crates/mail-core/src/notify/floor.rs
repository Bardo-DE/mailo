//! When each account was first watched, which is where "new" begins.
//!
//! An account's first sync stores every message it has ever received, a few hundred per pass and
//! over many passes, and every one of them is "stored for the first time". Announcing those would
//! raise thousands of notifications for mail the user read years ago. So the first watched pass
//! writes down when it ran, once, and a message dated before that is backfill however late the
//! pass that stores it.
//!
//! Persisted (`notify_floor`, migration 0010) and never moved, so a restart neither re-arms —
//! which would silence the mail that arrived while nothing was watching — nor forgets. A message
//! is never announced twice either way: it is an arrival only on the pass that first stores it,
//! and a stored message is never stored for the first time again.

use crate::error::CoreError;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_store::Store;

/// The account's floor, arming it at `now` if nothing has watched it before.
pub async fn armed(
    store: &Store,
    account: &AccountId,
    now: Timestamp,
) -> Result<Timestamp, CoreError> {
    let mut write = store.write().await?;
    let floor = mail_store::account::arm_notify_floor(&mut write, account, now).await?;
    write.commit().await?;
    Ok(floor)
}
