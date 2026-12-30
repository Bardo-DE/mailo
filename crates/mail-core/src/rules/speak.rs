//! What a rule asks that only a running client can do: forward a message, answer it from a
//! template, or say it arrived ([`RuleAction::speaks`]).
//!
//! The arrival fold decides which rules fire and leaves these to its caller
//! ([`mail_logic::arrival::Arrival::effects`]), so that it never builds mail or raises a
//! notification itself. A sync pass carries them out before its outbox drain, so what they send
//! leaves in the same pass.
//!
//! A forward carries every attachment of its message or is not made. One with attachments still
//! on the server is held ([`mail_store::rule::hold_forward`]) until a pass has fetched them
//! ([`waiting`], [`forward_held`]). A forward or reply that cannot be made is kept as not done
//! ([`mail_store::not_done`]), so the person is told.

use super::guard;
use crate::error::{CoreError, Logged};
use crate::rules::RuleError;
use jiff::Timestamp;
use mail_domain::{
    Address, Attachment, EmailAddress, Inline, Message, MessageId, RuleAction, Section,
};
use mail_logic::arrival::{ArrivalEffect, DraftRequest};
use mail_logic::compose::Leaves;
use mail_logic::compose::{ATTACHMENT_BUDGET, Writing};
use mail_logic::fetch::{REASON_AT_MOST, said};
use mail_logic::own::Own;
use mail_logic::rules::guard::{Occasion, Refusal};
use mail_store::not_done::Automatic;
use mail_store::rule::HeldForward;
use mail_store::{Store, StoreError};

/// Carry out `effects`, in order, and return the messages a rule asked to hear of, once each, for
/// the pass's notifications to say. A forward or reply that cannot be made — a template since
/// deleted, an account with no server to send from — is kept as not done and the rest go on: one
/// rule's trouble is no reason to keep another's mail back. A forward or reply the guard refuses
/// ([`guard::guard`]) is not made, and is not an error.
///
/// Each makes and queues a draft in transactions of its own, so the arrival that asked for them
/// is committed first.
pub async fn carry_out(
    store: &Store,
    effects: &[ArrivalEffect],
    occasion: Occasion,
    now: Timestamp,
) -> Vec<MessageId> {
    let noted = effects
        .iter()
        .filter_map(|effect| match effect {
            ArrivalEffect::Notice(message) => Some(*message),
            ArrivalEffect::RuleSend(_) => None,
        })
        .fold(Vec::new(), |mut noted, message| {
            if !noted.contains(&message) {
                noted.push(message);
            }
            noted
        });
    let sends: Vec<&DraftRequest> = effects
        .iter()
        .filter_map(|effect| match effect {
            ArrivalEffect::RuleSend(one) => Some(one),
            ArrivalEffect::Notice(_) => None,
        })
        .collect();
    if sends.is_empty() {
        return noted;
    }
    let own = own_addresses(store)
        .await
        .or_log_default("the user's addresses");
    for one in sends {
        let what = match &one.action {
            RuleAction::Forward(_) => Automatic::Forward,
            RuleAction::Reply(_) => Automatic::Reply,
            _ => continue,
        };
        // Without the message there is no account or subject to say it of.
        let Some(message) = message_of(store, one.message)
            .await
            .or_log("a rule could not read the message it was to send for")
        else {
            continue;
        };
        let done = match &one.action {
            RuleAction::Forward(to) => forward(store, one, &message, to, &own, occasion, now).await,
            RuleAction::Reply(template) => {
                reply(store, one, &message, template, &own, occasion, now).await
            }
            _ => Ok(()),
        };
        if let Err(why) = done {
            let kept = async {
                let mut write = store.write().await?;
                let named = (Some(message.id), message.subject.as_str());
                keep(
                    &mut write,
                    &message.account,
                    what,
                    named,
                    &why.to_string(),
                    now,
                )
                .await?;
                write.commit().await?;
                Ok::<_, StoreError>(())
            }
            .await;
            kept.or_log("a rule's failure to send could not be kept");
        }
    }
    noted
}

/// Keeps that what a rule was to send about `message` was not made, for `why`.
async fn keep(
    write: &mut mail_store::Write,
    account: &mail_domain::AccountId,
    what: Automatic,
    message: (Option<MessageId>, &str),
    why: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    // Words that say nothing are kept as they are: there is nothing fitter to show.
    let why = said(why, REASON_AT_MOST).unwrap_or_else(|| why.to_owned());
    mail_store::not_done::keep_automatic(write, account, what, message, &why, now).await
}

/// The forwards `account` holds until their attachments are here. One that cannot be read is
/// said in the log and left for the next pass.
pub async fn waiting(store: &Store, account: &mail_domain::AccountId) -> Vec<HeldForward> {
    let read = async {
        let mut read = store.read().await?;
        mail_store::rule::held_forwards(&mut read, account).await
    };
    read.await
        .or_log_default("the forwards waiting for attachments could not be read")
}

/// The sections of `message` that are attachments still on the server.
pub async fn missing_parts(store: &Store, message: MessageId) -> Result<Vec<Section>, StoreError> {
    Ok(message_of(store, message)
        .await?
        .attachments
        .into_iter()
        .filter(|a| a.inline == Inline::Attached)
        .filter_map(|a| match a.content {
            mail_domain::PartContent::Remote { section } => Some(section),
            _ => None,
        })
        .collect())
}

/// Make the forward `held`, its attachments being here, and let go of it in the same transaction,
/// so it is made once. One that cannot be made is given up ([`give_up`]).
pub async fn forward_held(store: &Store, held: &HeldForward, now: Timestamp) {
    let made = async {
        let message = match held.message {
            Some(id) => message_of(store, id).await?,
            None => return Err(CoreError::from(RuleError::MessageGone)),
        };
        let to = held
            .to
            .parse::<EmailAddress>()
            .map_err(|_| RuleError::NotAnAddressToForwardTo(held.to.clone()))?;
        may_send(store, &message).await?;
        pass_on(store, &message, to, Some(held), now).await?;
        Ok::<_, CoreError>(())
    }
    .await;
    if let Err(why) = made {
        give_up(store, held, &why.to_string(), now).await;
    }
}

/// Let go of the forward `held` without making it, and keep that it was not made, for `why`.
pub async fn give_up(store: &Store, held: &HeldForward, why: &str, now: Timestamp) {
    let kept = async {
        let mut write = store.write().await?;
        mail_store::rule::release_forward(&mut write, held.id).await?;
        keep(
            &mut write,
            &held.account,
            Automatic::Forward,
            (held.message, &held.subject),
            why,
            now,
        )
        .await?;
        write.commit().await?;
        Ok::<_, StoreError>(())
    }
    .await;
    kept.or_log("a forward that could not be made could not be kept as not done");
}

/// Every address the user sends from, read in a snapshot of its own.
async fn own_addresses(store: &Store) -> Result<Own, StoreError> {
    let mut read = store.read().await?;
    crate::notify::own_addresses(&mut read).await
}

/// The message `id`, read in a snapshot of its own.
async fn message_of(store: &Store, id: MessageId) -> Result<Message, StoreError> {
    let mut read = store.read().await?;
    crate::read::message(&mut read, id)
        .await?
        .ok_or(StoreError::NotFound { what: "message" })
}

/// Whether the account of `message` may send now, asked before a draft is made that would be left
/// behind unsent, or a sender recorded as answered who was not.
async fn may_send(store: &Store, message: &Message) -> Result<(), CoreError> {
    let accounts = crate::gather::acting_accounts(&mut store.read().await?).await?;
    crate::compose::freeze::sends_from(&message.account, &accounts)
}

/// Make `draft` the rule's, not a person's, and queue it.
///
/// A rule's message is not encrypted, whatever it answers: it says the rule's words, nothing that
/// was decrypted, and no one is there to choose what to do about a missing key.
async fn send(
    store: &Store,
    mut draft: mail_domain::Draft,
    now: Timestamp,
) -> Result<(), CoreError> {
    draft.automatic = true;
    (draft.openpgp, draft.smime) = (None, None);
    let mut write = store.write().await?;
    crate::compose::save(&mut write, &draft).await?;
    write.commit().await?;
    crate::compose::queue(
        store,
        &mail_auth::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::Now,
        now,
    )
    .await?;
    Ok(())
}

async fn forward(
    store: &Store,
    one: &DraftRequest,
    message: &Message,
    to: &str,
    own: &Own,
    occasion: Occasion,
    now: Timestamp,
) -> Result<(), CoreError> {
    // A rule written before the address was checked: not a thing to hand a server.
    let not_one = || RuleError::NotAnAddressToForwardTo(to.to_owned());
    RuleAction::forward(to).map_err(|_| not_one())?;
    let to = to.trim().parse::<EmailAddress>().map_err(|_| not_one())?;
    // Never back to whoever sent it: two people's rules forwarding to each other would loop.
    if message.from.as_ref().is_some_and(|from| from.email == to) {
        return Ok(());
    }
    may_send(store, message).await?;
    match guard::guard(store, one, message, own, occasion, now).await {
        Ok(()) => {}
        Err(Refusal::NotHere) => return Err(CoreError::from(RuleError::NotDownloaded)),
        Err(_) => return Ok(()),
    }
    if attached(message).all(Attachment::is_here) {
        return pass_on(store, message, to, None, now).await;
    }
    // Too much to fetch for nothing: a part still on the server is counted at half the server's
    // figure, which is for its encoded bytes, and the exact sizes are asked once it is here.
    let at_least = attached(message).fold(0u64, |total, a| {
        total.saturating_add(if a.is_here() { a.size } else { a.size / 2 })
    });
    if at_least > ATTACHMENT_BUDGET {
        return Err(too_large());
    }
    let mut write = store.write().await?;
    mail_store::rule::hold_forward(
        &mut write,
        &message.account,
        message.id,
        &to.to_string(),
        &message.subject,
    )
    .await?;
    write.commit().await?;
    Ok(())
}

/// The parts of `message` a forward carries: a picture its HTML draws is not one.
fn attached(message: &Message) -> impl Iterator<Item = &Attachment> {
    message
        .attachments
        .iter()
        .filter(|a| a.inline == Inline::Attached)
}

fn too_large() -> CoreError {
    CoreError::from(RuleError::ForwardTooLarge {
        limit: mail_domain::human_size(ATTACHMENT_BUDGET),
    })
}

/// Draft the forward of `message` to `to` and queue it, letting go of `held` with the draft. A
/// draft that leaves an attachment behind is not kept.
async fn pass_on(
    store: &Store,
    message: &Message,
    to: EmailAddress,
    held: Option<&HeldForward>,
    now: Timestamp,
) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    if let Some(held) = held
        && !mail_store::rule::release_forward(&mut write, held.id).await?
    {
        // Another pass has it.
        return Ok(());
    }
    let draft = crate::compose::draft_forward(
        &mut write,
        message.id,
        &[Address::new(to)],
        "",
        now,
        &Writing::PLAIN,
    )
    .await?;
    let sizes: Vec<u64> = attached(message).map(|a| a.size).collect();
    if draft.attachments.len() < sizes.len() {
        let total = sizes
            .iter()
            .fold(0u64, |sum, size| sum.saturating_add(*size));
        return Err(match total > ATTACHMENT_BUDGET {
            true => too_large(),
            false => CoreError::from(RuleError::ForwardAttachment),
        });
    }
    write.commit().await?;
    send(store, draft, now).await
}

async fn reply(
    store: &Store,
    one: &DraftRequest,
    message: &Message,
    template: &str,
    own: &Own,
    occasion: Occasion,
    now: Timestamp,
) -> Result<(), CoreError> {
    let kept = {
        let mut read = store.read().await?;
        mail_store::draft::templates(&mut read, &message.account).await?
    }
    .into_iter()
    .find(|kept| kept.name == template)
    .ok_or_else(|| CoreError::from(RuleError::NoTemplate(template.to_owned())))?;
    may_send(store, message).await?;
    // Last: it is what records the sender as answered.
    match guard::guard(store, one, message, own, occasion, now).await {
        Ok(()) => {}
        Err(Refusal::NotHere) => return Err(CoreError::from(RuleError::NotDownloaded)),
        Err(_) => return Ok(()),
    }
    let mut write = store.write().await?;
    let draft = crate::compose::draft_auto_reply(&mut write, one.message, &kept.text, now).await?;
    write.commit().await?;
    send(store, draft, now).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support_tests::account;
    use mail_domain::{ReadState, ReplyScope, RuleId, Star};

    const PERSON: &str = "Return-Path: <a@b.c>\r\n\r\nShall we?";

    fn left(message: MessageId, action: RuleAction, made: Timestamp) -> ArrivalEffect {
        if action == RuleAction::Notify {
            return ArrivalEffect::Notice(message);
        }
        ArrivalEffect::RuleSend(DraftRequest {
            message,
            action,
            rule: RuleId::from_uuid(uuid::Uuid::from_u128(77)),
            made,
            reply_days: 4,
        })
    }

    async fn queued(store: &Store) -> usize {
        mail_store::testing::outbox_ops(store, &account())
            .await
            .len()
    }

    async fn setup(mail: &str) -> (tempfile::TempDir, Store, mail_domain::Message) {
        let (dir, store) = crate::support_tests::sqlite_with(&[("Lunch", mail, 10)]).await;
        mail_store::testing::add_identity(
            &store,
            &account(),
            "me@example.test",
            mail_domain::IsDefault::Default,
        )
        .await;
        let now = mail_domain::testing::now();
        let mut write = store.write().await.unwrap();
        // It has just arrived: unread (the shared store holds its messages as read).
        crate::write::apply(
            &mut write,
            &account(),
            &mail_domain::Patch {
                id: mail_domain::ChangeId::generate(),
                changes: vec![mail_domain::Change::MessageRead(
                    mail_domain::MessageId::from_uuid(uuid::Uuid::from_u128(0x9000)),
                    ReadState::Unread,
                )],
            },
            now,
        )
        .await
        .unwrap();
        // The rule the lefts name: its replies are remembered against it.
        mail_store::rule::put(
            &mut write,
            &mail_domain::Rule {
                id: RuleId::from_uuid(uuid::Uuid::from_u128(77)),
                account: account(),
                name: "Away".to_owned(),
                position: 1,
                state: mail_domain::RuleState::Enabled,
                filter: mail_domain::Filter::All,
                actions: vec![RuleAction::Reply("Away".to_owned())],
                after: mail_domain::AfterMatch::Continue,
                made: now - jiff::SignedDuration::from_hours(24),
                reply_days: 4,
            },
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
        let kept = mail_store::in_write!(store, |write| crate::compose::draft_new(
            &mut write,
            account(),
            &[],
            "",
            "Back soon.",
            now,
            &Writing::PLAIN
        )
        .await
        .unwrap());
        mail_store::in_write!(store, |write| crate::template::save(
            &mut write, kept.id, "Away", now
        )
        .await
        .unwrap());
        let message =
            crate::support_tests::message(0, "Lunch", mail, 10, ReadState::Unread, Star::Unstarred);
        (dir, store, message)
    }

    /// A forward and a templated reply go into the outbox, a notification is handed back, and
    /// a reply to a template that is not there is left alone.
    #[tokio::test]
    async fn what_rules_left_is_queued_or_handed_back() {
        let (_dir, store, message) = setup(PERSON).await;
        let now = mail_domain::testing::now();
        let made = now - jiff::SignedDuration::from_hours(24);
        let left = vec![
            left(message.id, RuleAction::Notify, made),
            left(
                message.id,
                RuleAction::Forward("me@elsewhere.example".to_owned()),
                made,
            ),
            left(message.id, RuleAction::Reply("Away".to_owned()), made),
            left(
                message.id,
                RuleAction::Reply("No such template".to_owned()),
                made,
            ),
            left(message.id, RuleAction::Notify, made),
        ];
        let before = queued(&store).await;
        let noted = carry_out(&store, &left, Occasion::Arrival, now).await;
        assert_eq!(noted, vec![message.id], "said once");
        assert_eq!(
            queued(&store).await - before,
            2,
            "the forward and the reply"
        );
    }

    /// Machines' mail, and mail from before the rule, send nothing; the person's own ask sends
    /// the older mail; the same sender is answered once in the rule's days.
    #[tokio::test]
    async fn automatic_sends_keep_to_the_guard() {
        let now = mail_domain::testing::now();
        let made = now - jiff::SignedDuration::from_hours(24);
        // A list's mail: no forward and no reply.
        let (_dir, store, message) =
            setup("Return-Path: <a@b.c>\r\nList-Id: <x.example>\r\n\r\nHi").await;
        let before = queued(&store).await;
        let both = vec![
            left(
                message.id,
                RuleAction::Forward("me@elsewhere.example".to_owned()),
                made,
            ),
            left(message.id, RuleAction::Reply("Away".to_owned()), made),
        ];
        carry_out(&store, &both, Occasion::Arrival, now).await;
        assert_eq!(queued(&store).await, before, "list mail is not answered");

        // Dated before the rule: not on arrival, yes when the person asked.
        let (_dir, store, message) = setup(PERSON).await;
        let before = queued(&store).await;
        let late = vec![left(
            message.id,
            RuleAction::Reply("Away".to_owned()),
            now + jiff::SignedDuration::from_hours(24),
        )];
        carry_out(&store, &late, Occasion::Arrival, now).await;
        assert_eq!(queued(&store).await, before, "history is not answered");
        carry_out(&store, &late, Occasion::Asked, now).await;
        assert_eq!(queued(&store).await - before, 1, "asked for, it is");

        // The same sender again within the rule's days: no second reply; after them: yes.
        carry_out(
            &store,
            &late,
            Occasion::Asked,
            now + jiff::SignedDuration::from_hours(24),
        )
        .await;
        assert_eq!(queued(&store).await - before, 1, "once in four days");
        carry_out(
            &store,
            &late,
            Occasion::Asked,
            now + jiff::SignedDuration::from_hours(24 * 5),
        )
        .await;
        assert_eq!(queued(&store).await - before, 2, "and again after");
    }

    const SEALED: &str = "Return-Path: <a@b.c>\r\nContent-Type: multipart/encrypted; \
         protocol=\"application/pgp-encrypted\"; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n\
         --b\r\nContent-Type: application/octet-stream\r\n\r\n\
         -----BEGIN PGP MESSAGE-----\r\n\r\nAAAA\r\n-----END PGP MESSAGE-----\r\n\
         --b--\r\n";

    /// A rule's reply to encrypted mail leaves unencrypted: with no key held it would otherwise
    /// stay behind as a draft, with its sender counted as answered.
    #[tokio::test]
    async fn a_rules_reply_to_encrypted_mail_is_queued_unencrypted() {
        let (_dir, store, message) = setup(SEALED).await;
        let now = mail_domain::testing::now();
        // A person's reply to it would be encrypted.
        let mut write = store.write().await.unwrap();
        let theirs = crate::compose::draft_reply(
            &mut write,
            message.id,
            ReplyScope::Sender,
            "",
            now,
            &Writing::PLAIN,
        )
        .await
        .unwrap();
        drop(write);
        assert!(theirs.openpgp.is_some(), "{theirs:?}");

        let before = queued(&store).await;
        let reply = vec![left(
            message.id,
            RuleAction::Reply("Away".to_owned()),
            now - jiff::SignedDuration::from_hours(24),
        )];
        carry_out(&store, &reply, Occasion::Arrival, now).await;
        assert_eq!(queued(&store).await - before, 1);
        let mut read = store.read().await.unwrap();
        let drafts = crate::read::drafts(&mut read, &account()).await.unwrap();
        let sent: Vec<_> = drafts.iter().filter(|d| d.automatic).collect();
        assert!(
            matches!(sent.as_slice(), [d] if d.openpgp.is_none() && d.smime.is_none()),
            "{drafts:?}"
        );
    }

    /// What a rule sends is marked as a machine's.
    #[tokio::test]
    async fn what_a_rule_queues_is_an_automatic_draft() {
        let (_dir, store, message) = setup(PERSON).await;
        let now = mail_domain::testing::now();
        let reply = vec![left(
            message.id,
            RuleAction::Reply("Away".to_owned()),
            now - jiff::SignedDuration::from_hours(24),
        )];
        carry_out(&store, &reply, Occasion::Arrival, now).await;
        let mut read = store.read().await.unwrap();
        let drafts = crate::read::drafts(&mut read, &account()).await.unwrap();
        assert!(
            drafts
                .iter()
                .any(|d| d.automatic && d.in_reply_to == Some(message.id)),
            "{drafts:?}"
        );
    }

    /// Makes `message`'s one attachment a part of `size` bytes still on the server.
    async fn on_the_server(store: &Store, message: MessageId, size: u64) {
        let mut write = store.write().await.unwrap();
        let mut record = mail_store::message::get(&mut write, message)
            .await
            .unwrap()
            .unwrap()
            .record;
        record.parts = vec![mail_store::message::Part {
            name: Some("report.pdf".to_owned()),
            mime: "application/pdf".to_owned(),
            size,
            inline: Inline::Attached,
            content: mail_store::message::Content::Remote("2".parse().unwrap()),
        }];
        mail_store::message::rewrite(&mut write, &record)
            .await
            .unwrap();
        write.commit().await.unwrap();
    }

    async fn not_done(store: &Store) -> Vec<mail_store::not_done::NotDone> {
        let mut read = store.read().await.unwrap();
        mail_store::not_done::list(&mut read).await.unwrap()
    }

    fn forwarded(message: MessageId, now: Timestamp) -> Vec<ArrivalEffect> {
        vec![left(
            message,
            RuleAction::Forward("me@elsewhere.example".to_owned()),
            now - jiff::SignedDuration::from_hours(24),
        )]
    }

    #[tokio::test]
    async fn a_forward_waits_for_its_attachments_and_is_made_once() {
        let (_dir, store, message) = setup(PERSON).await;
        let now = mail_domain::testing::now();
        on_the_server(&store, message.id, 900).await;
        let before = queued(&store).await;
        for _ in 0..2 {
            carry_out(&store, &forwarded(message.id, now), Occasion::Arrival, now).await;
        }
        assert_eq!(queued(&store).await, before, "not without its attachment");
        let held = waiting(&store, &account()).await;
        let [one] = held.as_slice() else {
            panic!("held once: {held:?}");
        };
        let missing = missing_parts(&store, message.id).await.unwrap();
        assert_eq!(missing.len(), 1);

        let mut write = store.write().await.unwrap();
        let blob = mail_store::blob::put(&mut write, b"%PDF-1.4")
            .await
            .unwrap();
        mail_store::message::hold_part(&mut write, message.id, &missing[0], blob, 8)
            .await
            .unwrap();
        write.commit().await.unwrap();
        forward_held(&store, one, now).await;
        forward_held(&store, one, now).await;
        assert_eq!(queued(&store).await - before, 1);
        assert!(waiting(&store, &account()).await.is_empty());
        assert!(not_done(&store).await.is_empty());
    }

    #[tokio::test]
    async fn a_forward_over_the_budget_or_given_up_is_said_and_not_sent() {
        let (_dir, store, message) = setup(PERSON).await;
        let now = mail_domain::testing::now();
        on_the_server(&store, message.id, ATTACHMENT_BUDGET * 3).await;
        let before = queued(&store).await;
        carry_out(&store, &forwarded(message.id, now), Occasion::Arrival, now).await;
        assert!(waiting(&store, &account()).await.is_empty());
        let said = not_done(&store).await;
        let [one] = said.as_slice() else {
            panic!("one notice: {said:?}");
        };
        assert_eq!(
            (&one.kind, one.subject.as_deref()),
            (&mail_domain::Missed::Forward, Some("Lunch"))
        );
        assert!(one.why.contains("over"), "{}", one.why);

        on_the_server(&store, message.id, 900).await;
        carry_out(&store, &forwarded(message.id, now), Occasion::Arrival, now).await;
        let held = waiting(&store, &account()).await;
        give_up(&store, &held[0], "NO no such part", now).await;
        assert!(waiting(&store, &account()).await.is_empty());
        assert_eq!(not_done(&store).await.len(), 2);
        assert_eq!(queued(&store).await, before);
    }

    #[tokio::test]
    async fn a_reply_from_a_template_that_is_gone_is_said() {
        let (_dir, store, message) = setup(PERSON).await;
        let now = mail_domain::testing::now();
        let reply = vec![left(
            message.id,
            RuleAction::Reply("No such template".to_owned()),
            now,
        )];
        carry_out(&store, &reply, Occasion::Arrival, now).await;
        let said = not_done(&store).await;
        let [one] = said.as_slice() else {
            panic!("one notice: {said:?}");
        };
        assert_eq!(one.kind, mail_domain::Missed::Reply);
        assert!(one.why.contains("No such template"), "{}", one.why);
    }
}
