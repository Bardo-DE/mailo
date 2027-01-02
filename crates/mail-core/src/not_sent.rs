//! A message that was not sent, said on the desktop.
//!
//! A draft whose send failed and is not tried again by itself
//! ([`mail_domain::SendState::not_sent`]) is said once for each way it fails: the claim is kept on
//! the draft, so no later sweep, launch or process says it again, and taking the draft up again
//! starts over.

use crate::error::CoreError;
use mail_logic::notify::{Notifier, not_sent};
use mail_store::{Reads, Store, StoreError};

/// The drafts with a failure that is to be said and has not been.
async fn unsaid(reads: &mut impl Reads) -> Result<Vec<mail_domain::Draft>, StoreError> {
    let mut failed = Vec::new();
    for id in mail_store::draft::unsaid_failures(reads).await? {
        if let Some(draft) = crate::read::draft(reads, id).await?
            && draft.state.not_sent()
        {
            failed.push(draft);
        }
    }
    Ok(failed)
}

/// Claim every failure not yet said, and say each through `notifier`. With none, as for a failure
/// the person has in front of them in the window, they are claimed and nothing is shown.
pub async fn announce(store: &Store, notifier: Option<&dyn Notifier>) -> Result<(), CoreError> {
    // Looked for first without the writer, which this is asked for far more often than it finds.
    let mut read = store.read().await?;
    if unsaid(&mut read).await?.is_empty() {
        return Ok(());
    }
    drop(read);
    let mut write = store.write().await?;
    let failed = unsaid(&mut write).await?;
    for draft in &failed {
        mail_store::draft::set_failure_said(&mut write, draft.id).await?;
    }
    write.commit().await?;
    if let Some(notifier) = notifier {
        for draft in failed {
            notifier.show(&not_sent(draft.account, &draft.subject));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
