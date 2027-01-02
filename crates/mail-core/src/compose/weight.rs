//! How large a message is, against the largest its account's server takes: said in the composer
//! before Send, rather than learnt from a refusal after it.
//!
//! The limit is what the sending server said, where it said one: SMTP's `SIZE` in the `EHLO` of
//! the last submission, or a JMAP session's upload limits, both kept beside the account's
//! capabilities as the runtime hears them. Microsoft Graph says nothing, and takes what its
//! upload sessions take. Anything else is measured against [`USUAL_LIMIT`].
//!
//! The two kinds of limit count different things. SMTP and JMAP count the message as it goes,
//! attachments in base64; Graph and the usual limit count what the person attached. A [`Weight`]
//! holds both, and [`Weight::against`] reads the one a limit means.

use mail_domain::{AccountId, MessageId, Section};
use mail_domain::{AccountPlan, Draft};
use mail_store::Reads;

use mail_logic::compose::weight::{Picture, SendLimit, Weight};

use super::pictures;
use super::submit;
use crate::error::{CoreError, Logged};

/// The plan `account` sends by, if there is one and it reads.
async fn plan_of(reads: &mut impl Reads, account: &AccountId) -> Option<AccountPlan> {
    mail_store::account::get(reads, account)
        .await
        .or_log("the sending account could not be read")
        .flatten()
        .map(|stored| stored.plan)
}

/// The largest message `account` sends: what its server said, where it said one.
pub async fn send_limit(reads: &mut impl Reads, account: &AccountId) -> SendLimit {
    // An account that is not there still sends through the server that said what it takes.
    let way = plan_of(reads, account)
        .await
        .map_or_else(submit::unread, |plan| submit::of(&plan.outgoing));
    let stored = mail_store::account::send_limit(reads, account)
        .await
        .or_log("the sending server's size limit could not be read")
        .flatten();
    way.limit(stored)
}

/// The most the files of a forward from `account` come to ([`mail_logic::compose::carry_budget`]).
pub async fn carry_budget(reads: &mut impl Reads, account: &AccountId) -> u64 {
    mail_logic::compose::carry_budget(send_limit(reads, account).await)
}

/// The most the files attached to a message from `account` come to
/// ([`mail_logic::compose::attach_cap`]).
pub async fn attach_cap(reads: &mut impl Reads, account: &AccountId) -> u64 {
    mail_logic::compose::attach_cap(send_limit(reads, account).await)
}

/// The parts of `message` still on the server that a forward of it is worth downloading first.
pub async fn forward_fetches(
    reads: &mut impl Reads,
    message: MessageId,
) -> Result<Vec<Section>, CoreError> {
    let message = super::message_of(reads, message).await?;
    let budget = carry_budget(reads, &message.account).await;
    Ok(mail_logic::compose::forward_fetches(
        &message.attachments,
        budget,
    ))
}

/// The names of the files of the message `draft` forwards that it does not carry, for a forward
/// just made to be told of ([`mail_logic::compose::left_behind`]). None for a draft that is no
/// forward, or whose original is gone.
pub async fn left_behind(reads: &mut impl Reads, draft: &Draft) -> Result<Vec<String>, CoreError> {
    let Some(original) = draft.forward_of else {
        return Ok(Vec::new());
    };
    // An original since deleted has nothing to compare against.
    let Some(original) = crate::read::message(reads, original).await? else {
        return Ok(Vec::new());
    };
    let html = match &draft.original {
        Some(passed) => Some((crate::read::blob(reads, &passed.html).await?, passed)),
        None => None,
    };
    // What was put as text reads as it was.
    let html = html
        .as_ref()
        .map(|(bytes, passed)| (String::from_utf8_lossy(bytes), passed));
    Ok(mail_logic::compose::left_behind(
        &original.attachments,
        &draft.attachments,
        html.as_ref()
            .map(|(html, passed)| (html.as_ref(), passed.pictures.as_slice())),
    ))
}

/// Whether `account` can ask for delivery reports (RFC 3461). Graph's `sendMail` has no way to,
/// so the composer does not offer the choice there; every other way of sending takes it, and a
/// account that is not there leaves the choice offered.
pub async fn can_ask_delivery_report(reads: &mut impl Reads, account: &AccountId) -> bool {
    plan_of(reads, account)
        .await
        .map_or_else(submit::unread, |plan| submit::of(&plan.outgoing))
        .asks_delivery_reports()
}

/// How large `draft` is, its stored files read and its pictures measured at every size. Reads
/// and decodes every picture, so it is for a thread that does not draw.
///
/// A file the store no longer has counts as nothing: it cannot be sent either, and Send says so.
pub async fn weigh(reads: &mut impl Reads, draft: &Draft) -> Weight {
    let mut body = draft.text.len() + draft.html.as_ref().map_or(0, String::len);
    let mut held = Vec::with_capacity(draft.attachments.len());
    for a in &draft.attachments {
        held.push(
            crate::read::blob(reads, &a.blob)
                .await
                .or_log("an attachment could not be read to weigh it"),
        );
    }
    // A message passed on as it was goes as it is, whatever size is chosen for the pictures.
    if let Some(original) = &draft.original {
        body += original.text.len();
        let blobs = std::iter::once(original.html)
            .chain(original.pictures.iter().map(|picture| picture.blob));
        for blob in blobs {
            let size = mail_store::blob::size(reads, &blob)
                .await
                .or_log("a forwarded message's size could not be read")
                .flatten();
            // One the store no longer has counts as nothing, as a file does.
            body += size.unwrap_or(0) as usize;
        }
    }
    let files: Vec<([u64; 4], Picture)> = held
        .into_iter()
        .flatten()
        .map(|bytes| {
            let picture = if pictures::resizable(&bytes) {
                Picture::Yes
            } else {
                Picture::No
            };
            (pictures::sizes(&bytes), picture)
        })
        .collect();
    Weight::of(body as u64, &files)
}

#[cfg(test)]
#[path = "weight_tests.rs"]
mod tests;
