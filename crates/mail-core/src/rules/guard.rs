//! When a rule may send mail on its own: the one question every automatic send asks, over the
//! store.
//!
//! What may be sent for (the headers, the sender, how fresh the mail is) is
//! `mail_logic::rules::guard`; this reads the message's bytes, and remembers whom a Reply has
//! answered already. Reply and Forward both ask [`guard`] before they make a draft; nothing else
//! decides.

use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::{Message, RuleId};
use mail_logic::arrival::DraftRequest;
use mail_logic::own::Own;
use mail_logic::rules::guard::{
    Occasion, Refusal, Sends, headers_allow, reply_allowed, timely,
};
use mail_store::{Store, StoreError};

/// Whether the rule behind `left` may send for `message`, and, for a Reply, that it has now
/// answered the sender. The one function every automatic send goes through.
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
        let within = jiff::SignedDuration::from_hours(24 * i64::from(left.reply_days));
        // A claim that cannot be made (said in the log) is a sender not free to be answered.
        let free = claim_reply(store, left.rule, from.email.as_str(), now, within)
            .await
            .or_log_default("a reply could not be claimed");
        if !free {
            return Err(Refusal::Recently);
        }
    }
    Ok(())
}

/// Whether `rule` may answer `sender` now, at most once in `within`, and if so, that it has.
async fn claim_reply(
    store: &Store,
    rule: RuleId,
    sender: &str,
    now: Timestamp,
    within: jiff::SignedDuration,
) -> Result<bool, StoreError> {
    let mut write = store.write().await?;
    let last = mail_store::rule::last_reply(&mut write, rule, sender).await?;
    if !reply_allowed(last, now, within) {
        return Ok(false);
    }
    mail_store::rule::record_reply(&mut write, rule, sender, now).await?;
    write.commit().await?;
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
