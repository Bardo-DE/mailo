//! What the user teaches the junk filter, over the store.
//!
//! What the words say, whether a sender is spared, the policy and the server's verdict are
//! `mail_logic::junk`, and judging a pass's arrivals is one step of the arrival fold
//! (`mail_logic::arrival`, run by [`crate::arrival`]). This keeps what the user teaches
//! ([`learn`]). The counts live in the store, per account (`junk_words`); [`learn`] is what the
//! window's Spam and Not Spam call ([`crate::act::perform`]).
//!
//! The filter also learns without being asked ([`learn_held`]), from what is in Spam and from
//! mail the user has shown they want, behind each timed sync pass. It moves and marks nothing.

use crate::error::CoreError;
use crate::mail::Mail;
use crate::runtime::Logged;
use mail_domain::{AccountId, Judged, Message};
use mail_logic::junk::{Filtering, Learned, words};
use mail_store::{Store, StoreError, Write};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How far back mail in Spam teaches: the newest of it.
const SPAM_SAMPLE: u32 = 500;

/// How far back wanted mail teaches: among the account's newest messages.
const WANTED_SAMPLE: u32 = 2000;

/// How many messages are learned in one write, so that the writer is not held for long.
const BATCH: u32 = 10;

/// How long the writer is left to others between two batches.
const REST: Duration = Duration::from_millis(50);

/// Learns what `accounts` hold that teaches the filter, behind the operation that asked. Nothing
/// with the filter off.
pub(crate) fn learn_later(mail: &Mail, accounts: &[AccountId]) {
    if mail.junk().filtering == Filtering::Off {
        return;
    }
    let store = Arc::clone(mail.store());
    let accounts = accounts.to_vec();
    mail.background().start(mail.runtime(), async move |stop| {
        for account in accounts {
            learn_held(&store, &account, &stop)
                .await
                .or_log("the junk filter could not learn from the mail here");
        }
    });
}

/// Learns every message of `account` that teaches the filter by where it is and what was done
/// with it ([`mail_store::junk::unlearned`]) and has not yet, a batch at a time, ending after
/// the batch it is at when told to `stop`. How many it learned.
pub async fn learn_held(
    store: &Store,
    account: &AccountId,
    stop: &CancellationToken,
) -> Result<usize, StoreError> {
    let mut learned = 0;
    for (judged, sample) in [(Judged::Spam, SPAM_SAMPLE), (Judged::Ham, WANTED_SAMPLE)] {
        while !stop.is_cancelled() {
            // Looked for without the writer first: most passes find nothing.
            let none = {
                let mut read = store.read().await?;
                mail_store::junk::unlearned(&mut read, account, judged, sample, 1)
                    .await?
                    .is_empty()
            };
            if none {
                break;
            }
            let mut write = store.write().await?;
            // Asked again under the writer, so that what the user has just said is not undone.
            let ids =
                mail_store::junk::unlearned(&mut write, account, judged, sample, BATCH).await?;
            for id in ids {
                let Some(message) = crate::read::message(&mut write, id).await? else {
                    continue;
                };
                mail_store::junk::learn(&mut write, account, id, &words(&message), judged).await?;
                learned += 1;
            }
            write.commit().await?;
            tokio::time::sleep(REST).await;
        }
    }
    Ok(learned)
}

/// Learn `messages` as junk or not: the window's Spam and Not Spam. Each is counted once, and
/// one learned the other way before is taken back first.
pub async fn learn(
    write: &mut Write,
    messages: &[Message],
    judged: Judged,
) -> Result<usize, CoreError> {
    let mut said = Vec::with_capacity(messages.len());
    for message in messages {
        said.push(
            mail_store::junk::learn(write, &message.account, message.id, &words(message), judged)
                .await?,
        );
    }
    Ok(said
        .into_iter()
        .filter(|said| *said != Learned::Unchanged)
        .count())
}

#[cfg(test)]
mod tests;
