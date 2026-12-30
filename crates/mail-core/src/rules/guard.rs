//! When a rule may send mail on its own: the one question every automatic send asks, over the
//! store.
//!
//! What may be sent for (the headers, the sender, how fresh the mail is) is
//! `mail_logic::rules::guard`; this reads the message's bytes, and remembers whom a Reply has
//! answered already. Reply and Forward both ask [`guard`] before they make a draft; nothing else
//! decides.

use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::Message;
use mail_logic::arrival::DraftRequest;
use mail_logic::own::Own;
use mail_logic::rules::guard::{Occasion, Refusal, Sends, headers_allow, reply_allowed, timely};
use mail_store::{Reads, Store, StoreError, Write};

/// Whether the rule behind `left` may send for `message`. The one function every automatic send
/// goes through. A Reply that may be sent is recorded by [`claim_reply`], in the transaction that
/// queues it.
pub async fn guard(
    store: &Store,
    left: &DraftRequest,
    message: &Message,
    own: &Own,
    occasion: Occasion,
    now: Timestamp,
) -> Result<(), Refusal> {
    let Some(sends) = Sends::of(&left.action) else {
        // Saying it arrived sends nothing.
        return Ok(());
    };
    timely(occasion, left.made, message, now)?;
    // Nobody to answer or to tell apart from the user: an automatic send needs a sender.
    let Some(from) = &message.from else {
        return Err(Refusal::NoSender);
    };
    let raw = crate::export::raw_message(store, message.id)
        .await
        .or_log("a rule could not read a message")
        .flatten();
    headers_allow(raw.as_deref(), &from.email, own, sends)?;
    if sends == Sends::Reply {
        // One that cannot be asked (said in the log) is a sender not free to be answered.
        let free = async {
            let mut read = store.read().await?;
            free_to_answer(&mut read, left, from.email.as_str(), now).await
        }
        .await
        .or_log_default("whom a rule has answered could not be read");
        if !free {
            return Err(Refusal::Recently);
        }
    }
    Ok(())
}

/// Whether the rule behind `left` has not answered `sender` within its days.
async fn free_to_answer(
    reads: &mut impl Reads,
    left: &DraftRequest,
    sender: &str,
    now: Timestamp,
) -> Result<bool, StoreError> {
    let within = jiff::SignedDuration::from_hours(24 * i64::from(left.reply_days));
    let last = mail_store::rule::last_reply(reads, left.rule, sender).await?;
    Ok(reply_allowed(last, now, within))
}

/// Records in `write` that the rule behind `left` answers `sender` now, unless it has within its
/// days. Whether it may: of two passes answering one sender, one is told so.
pub async fn claim_reply(
    write: &mut Write,
    left: &DraftRequest,
    sender: &str,
    now: Timestamp,
) -> Result<bool, StoreError> {
    if !free_to_answer(write, left, sender, now).await? {
        return Ok(false);
    }
    mail_store::rule::record_reply(write, left.rule, sender, now).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{ReadState, RuleAction};

    #[tokio::test]
    async fn mail_a_rule_may_send_for_but_whose_bytes_are_not_here_is_not_sent_for() {
        use crate::support_tests::{at, message};
        use mail_domain::Star;
        let (_dir, store) = mail_store::testing::open().await;
        let now = at(10 * 86_400);
        let left = DraftRequest {
            message: mail_domain::MessageId::generate(),
            action: RuleAction::Forward("friend@example.test".to_owned()),
            rule: mail_domain::RuleId::generate(),
            made: at(0),
            reply_days: 7,
        };
        let message = message(1, "Hello", "Body", 86_400, ReadState::Read, Star::Unstarred);
        // Asked for by the person: old and read mail is theirs to send for. It goes on to read
        // the message's bytes, which this store lacks.
        assert_eq!(
            guard(
                &store,
                &left,
                &message,
                &Own::default(),
                Occasion::Asked,
                now
            )
            .await,
            Err(Refusal::NotHere)
        );
    }
}
