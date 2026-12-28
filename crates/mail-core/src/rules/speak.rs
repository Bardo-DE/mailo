//! What a rule asks that only a running client can do: forward a message, answer it from a
//! template, or say it arrived ([`RuleAction::speaks`]).
//!
//! The arrival fold decides which rules fire and leaves these to its caller
//! ([`mail_logic::arrival::Arrival::effects`]), so that it never builds mail or raises a
//! notification itself. A sync pass carries them out before its outbox drain, so what they send
//! leaves in the same pass.

use super::guard;
use crate::error::{CoreError, Logged};
use crate::rules::RuleError;
use jiff::Timestamp;
use mail_domain::{Address, EmailAddress, Message, MessageId, ReplyScope, RuleAction};
use mail_logic::arrival::{ArrivalEffect, DraftRequest};
use mail_logic::compose::Leaves;
use mail_logic::compose::Writing;
use mail_logic::own::Own;
use mail_logic::rules::guard::Occasion;
use mail_store::{Store, StoreError};

/// Carry out `effects`, in order, and return the messages a rule asked to hear of, once each, for
/// the pass's notifications to say. A forward or reply that cannot be made — a template since
/// deleted, an account with no server to send from — is logged and the rest go on: one rule's
/// trouble is no reason to keep another's mail back. A forward or reply the guard refuses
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
        match &one.action {
            RuleAction::Forward(to) => {
                forward(store, one, to, &own, occasion, now)
                    .await
                    .or_log("a rule could not forward a message");
            }
            RuleAction::Reply(template) => {
                reply(store, one, template, &own, occasion, now)
                    .await
                    .or_log("a rule could not reply to a message");
            }
            _ => {}
        }
    }
    noted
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
    to: &str,
    own: &Own,
    occasion: Occasion,
    now: Timestamp,
) -> Result<(), CoreError> {
    let message = message_of(store, one.message).await?;
    // Never back to whoever sent it: two people's rules forwarding to each other would loop.
    // A rule written before the address was checked: not a thing to hand a server.
    if RuleAction::forward(to).is_err() {
        return Ok(());
    }
    let Ok(to) = to.trim().parse::<EmailAddress>() else {
        return Ok(());
    };
    if message.from.as_ref().is_some_and(|from| from.email == to) {
        return Ok(());
    }
    may_send(store, &message).await?;
    if guard::guard(store, one, &message, own, occasion, now)
        .await
        .is_err()
    {
        return Ok(());
    }
    let mut write = store.write().await?;
    let draft = crate::compose::draft_forward(
        &mut write,
        one.message,
        &[Address::new(to)],
        "",
        now,
        &Writing::PLAIN,
    )
    .await?;
    write.commit().await?;
    send(store, draft, now).await
}

async fn reply(
    store: &Store,
    one: &DraftRequest,
    template: &str,
    own: &Own,
    occasion: Occasion,
    now: Timestamp,
) -> Result<(), CoreError> {
    let message = message_of(store, one.message).await?;
    let kept = {
        let mut read = store.read().await?;
        mail_store::draft::templates(&mut read, &message.account).await?
    }
    .into_iter()
    .find(|kept| kept.name == template)
    .ok_or_else(|| CoreError::from(RuleError::NoTemplate(template.to_owned())))?;
    may_send(store, &message).await?;
    // Last: it is what records the sender as answered.
    if guard::guard(store, one, &message, own, occasion, now)
        .await
        .is_err()
    {
        return Ok(());
    }
    let mut write = store.write().await?;
    let draft = crate::compose::draft_reply(
        &mut write,
        one.message,
        ReplyScope::Sender,
        &kept.text,
        now,
        &Writing::PLAIN,
    )
    .await?;
    write.commit().await?;
    send(store, draft, now).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support_tests::account;
    use mail_domain::{ReadState, RuleId, Star};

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
}
