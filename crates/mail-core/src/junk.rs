//! What the user teaches the junk filter, over the store.
//!
//! What the words say, whether a sender is spared, the policy and the server's verdict are
//! `mail_logic::junk`, and judging a pass's arrivals is one step of the arrival fold
//! (`mail_logic::arrival`, run by [`crate::arrival`]). This keeps what the user teaches
//! ([`learn`]). The counts live in the store, per account (`junk_words`); [`learn`] is what the
//! window's Spam and Not Spam call ([`crate::act::perform`]).

use crate::error::CoreError;
use mail_domain::{Judged, Message};
use mail_logic::junk::{Learned, words};
use mail_store::Write;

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
