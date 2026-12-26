//! Pressing send: a draft's bytes are frozen and its submission put in the outbox
//! (`compose::queue`), pressed again, scheduled, or refused.
//!
//! The account is a POP3 one that sends over SMTP, in a store of its own. Nothing here reaches a
//! server: it is the outbox that is looked at.

use crate::support::account;
use jiff::Timestamp;
use mail_core::compose;
use mail_core::compose::DraftError;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::write::CommitError;
use mail_core::{CoreError, Store};
use mail_domain::*;
use mail_logic::compose::Leaves;
use mail_store::account::{self as store_account, NewAccount};
use tempfile::TempDir;

const ME: IdentityId = IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b1"));

fn at(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
}

/// A store holding the POP3 account that sends over SMTP, with its one identity. Keep the folder
/// as long as the store.
async fn seeded() -> (TempDir, Store) {
    let (dir, store) = seed::open().await;
    let mut plan = mail_domain::presets::manual_pop3(
        "me@example.test",
        &mail_domain::presets::ManualPop3 {
            pop3: mail_domain::Endpoint {
                host: "pop.example.test".to_owned(),
                port: 995,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: "smtp.example.test".to_owned(),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        },
    )
    .plan;
    plan.outgoing = Outgoing::Smtp(Endpoint {
        host: "smtp.example.test".to_owned(),
        port: 465,
        tls: Tls::Implicit,
    });
    in_write!(store, |write| {
        store_account::put(
            &mut write,
            &NewAccount {
                id: &account(),
                plan: &plan,
                caps: None,
                at: crate::support::now(),
            },
        )
        .await
        .unwrap();
        store_account::insert_identity(
            &mut write,
            &Identity {
                id: ME,
                account: account(),
                from: Address {
                    name: Some("Me".to_owned()),
                    email: "me@example.test".parse().unwrap(),
                },
                reply_to: None,
                signature: None,
                default: IsDefault::Default,
            },
        )
        .await
        .unwrap()
    });
    (dir, store)
}

/// A draft to Bea, saved.
async fn written(store: &Store) -> Draft {
    in_write!(store, |write| {
        let draft = compose::draft_new(
            &mut write,
            account(),
            &[Address::new("bea@example.test".parse().unwrap())],
            "lunch on friday",
            "Shall we say one o'clock?",
            at(1),
            &mail_logic::compose::Writing::PLAIN,
        )
        .await
        .unwrap();
        compose::save(&mut write, &draft).await.unwrap();
        draft
    })
}

/// The draft `id` as stored.
async fn stored(store: &Store, id: DraftId) -> Draft {
    in_read!(store, |read| mail_core::read::draft(&mut read, id)
        .await
        .unwrap()
        .expect("the draft is stored"))
}

/// The submissions in the outbox, each with when it may leave.
async fn submissions(store: &Store) -> Vec<(DraftId, BlobHash, Timestamp)> {
    let due = in_read!(store, |read| mail_store::outbox::due(
        &mut read,
        &account(),
        at(1_000_000)
    )
    .await
    .unwrap());
    due.into_iter()
        .filter_map(|entry| match entry.op {
            ProtoOp::Submit { draft, raw, .. } => Some((draft, raw, entry.next_attempt)),
            _ => None,
        })
        .collect()
}

/// The reminders held for sent messages.
async fn reminders(store: &Store) -> Vec<mail_core::follow_up::Held> {
    in_read!(store, |read| mail_core::follow_up::held(&mut read).await)
}

#[tokio::test]
async fn a_draft_sent_is_one_submission_held_for_the_grace_and_the_draft_says_queued() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    let due = at(10) + jiff::SignedDuration::from_secs(5);
    let (queued, post) = compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::Now,
        due,
    )
    .await
    .unwrap();

    assert_eq!(queued.state, SendState::Queued);
    assert_eq!(stored(&store, draft.id).await.state, SendState::Queued);
    assert_eq!(post.rcpt_to, ["bea@example.test"]);
    let held = submissions(&store).await;
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].0, draft.id);
    assert_eq!(held[0].2, due);
    // What the outbox holds is the message `posting` made, frozen.
    let frozen = in_read!(store, |read| mail_store::blob::get(&mut read, &held[0].1)
        .await
        .unwrap()
        .expect("the frozen bytes are stored"));
    assert_eq!(frozen, post.message);
}

#[tokio::test]
async fn pressing_send_again_or_changing_its_time_leaves_one_submission() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::Now,
        at(10),
    )
    .await
    .unwrap();
    compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::Now,
        at(12),
    )
    .await
    .unwrap();
    assert_eq!(submissions(&store).await.len(), 1, "once, not twice");

    let later = at(3_600);
    let (scheduled, _) = compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::At(later),
        at(20),
    )
    .await
    .unwrap();
    assert_eq!(scheduled.state, SendState::Scheduled { at: later });
    let held = submissions(&store).await;
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].2, later, "held until the new time");
    assert_eq!(
        stored(&store, draft.id).await.state,
        SendState::Scheduled { at: later }
    );
}

#[tokio::test]
async fn a_time_that_has_gone_leaves_an_existing_schedule_alone() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    let later = at(3_600);
    compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::At(later),
        at(10),
    )
    .await
    .unwrap();
    let refused = compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::At(at(5)),
        at(20),
    )
    .await;
    assert!(matches!(
        refused,
        Err(compose::SendError::Other(CoreError::Draft(
            DraftError::SendTimePassed { .. }
        )))
    ));
    assert_eq!(submissions(&store).await.len(), 1);
    assert_eq!(
        stored(&store, draft.id).await.state,
        SendState::Scheduled { at: later }
    );
}

#[tokio::test]
async fn an_unsent_draft_is_editable_and_has_no_submission() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::Now,
        at(10),
    )
    .await
    .unwrap();
    let back = in_write!(store, |write| compose::unsend(&mut write, draft.id, at(11))
        .await
        .unwrap());
    assert_eq!(back.state, SendState::Editing);
    assert!(submissions(&store).await.is_empty());
    assert_eq!(stored(&store, draft.id).await.state, SendState::Editing);
}

#[tokio::test]
async fn a_sent_draft_cannot_be_sent_again() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::Now,
        at(10),
    )
    .await
    .unwrap();
    in_write!(store, |write| mail_store::draft::set_state(
        &mut write,
        draft.id,
        &SendState::Sending,
        at(11)
    )
    .await
    .unwrap());
    assert!(matches!(
        compose::queue(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            Leaves::Now,
            at(12)
        )
        .await,
        Err(compose::SendError::Other(CoreError::Draft(
            DraftError::AlreadySending
        )))
    ));
    assert_eq!(submissions(&store).await.len(), 1);
}

/// Asking, once queued, to be encrypted to someone there is no key for: the next press of send
/// is refused.
async fn asked_to_encrypt(store: &Store, draft: DraftId) {
    let mut queued = stored(store, draft).await;
    queued.openpgp = Some(Mode::Encrypt);
    in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftUpsert(Box::new(queued))],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
}

/// A refusal of the second press leaves the first as it was: its submission still in the outbox,
/// the bytes it froze, and the draft saying queued.
#[tokio::test]
async fn a_send_refused_leaves_the_queued_one_where_it_was() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::Now,
        at(10),
    )
    .await
    .unwrap();
    let before = submissions(&store).await;
    asked_to_encrypt(&store, draft.id).await;
    let queued_draft = stored(&store, draft.id).await;

    assert!(
        compose::queue(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            Leaves::Now,
            at(20)
        )
        .await
        .is_err()
    );
    assert_eq!(submissions(&store).await, before);
    assert_eq!(stored(&store, draft.id).await, queued_draft);
}

async fn queue_remind(
    store: &Store,
    draft: DraftId,
    leaves: Leaves,
    remind: Option<Timestamp>,
    now: Timestamp,
) -> Result<(Draft, mail_domain::mime::Posting), compose::SendError> {
    compose::queue_reminding(
        store,
        &mail_auth::Vault::in_memory(),
        &mail_logic::protection::no_passphrase,
        (draft, mail_logic::picture::PictureSize::Actual),
        (leaves, remind),
        now,
    )
    .await
}

/// The reminder is written with the submission, so a send that is queued has the reminder the
/// person asked for, and one sent again without asking for one has none.
#[tokio::test]
async fn a_reminder_is_held_with_the_send_and_let_go_with_it() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    let remind = at(86_400);
    queue_remind(&store, draft.id, Leaves::Now, Some(remind), at(10))
        .await
        .unwrap();
    let held = reminders(&store).await;
    assert_eq!(held.len(), 1);
    assert_eq!(
        (held[0].draft, held[0].at, held[0].set),
        (draft.id, remind, at(10))
    );
    let message_id = held[0].message_id.clone();

    // Sent again, the same message goes by the same id and the reminder moves with it.
    queue_remind(&store, draft.id, Leaves::Now, Some(at(172_800)), at(20))
        .await
        .unwrap();
    let held = reminders(&store).await;
    assert_eq!(held.len(), 1, "one, not two");
    assert_eq!(held[0].at, at(172_800));
    assert_eq!(held[0].message_id, message_id);

    queue_remind(&store, draft.id, Leaves::Now, None, at(30))
        .await
        .unwrap();
    assert!(reminders(&store).await.is_empty());
}

/// A send that is refused leaves the reminder its earlier press held, along with the submission.
#[tokio::test]
async fn a_send_refused_keeps_the_reminder_it_had() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    queue_remind(&store, draft.id, Leaves::Now, Some(at(86_400)), at(10))
        .await
        .unwrap();
    asked_to_encrypt(&store, draft.id).await;
    assert!(
        queue_remind(&store, draft.id, Leaves::Now, Some(at(99_999)), at(20))
            .await
            .is_err()
    );
    let held = reminders(&store).await;
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].at, at(86_400));
    assert_eq!(submissions(&store).await.len(), 1);
}

/// A draft edited between being read and being written is not sent as it was read: nothing is
/// written, and the next try freezes what is there.
#[tokio::test]
async fn a_draft_edited_while_its_send_was_made_is_frozen_again() {
    let (_dir, store) = seeded().await;
    let draft = written(&store).await;
    let snapshot = in_read!(store, |read| mail_core::gather::sending(
        &mut read,
        draft.id,
        mail_logic::picture::PictureSize::Actual
    )
    .await
    .unwrap());
    let frozen = compose::freeze::freeze(
        &snapshot,
        compose::freeze::Keys::idle(),
        Leaves::Now,
        None,
        at(10),
        compose::freeze::Ids::generate(),
    )
    .unwrap();

    // Edited by someone else after it was read.
    let edited = Draft {
        subject: "lunch on thursday".to_owned(),
        updated: at(5),
        ..stored(&store, draft.id).await
    };
    in_write!(store, |write| compose::save(&mut write, &edited)
        .await
        .unwrap());
    // Refused as a whole: the transaction is let go without a commit, bytes and all.
    let refused = {
        let mut write = store.write().await.unwrap();
        let raw = mail_store::blob::put(&mut write, &frozen.post.message)
            .await
            .unwrap();
        mail_core::write::commit(&mut write, &frozen.commit(raw)).await
    };
    assert!(matches!(refused, Err(CommitError::Stale)));
    assert!(submissions(&store).await.is_empty(), "nothing was queued");
    assert_eq!(stored(&store, draft.id).await.state, SendState::Editing);

    let (_, post) = compose::queue(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        Leaves::Now,
        at(20),
    )
    .await
    .unwrap();
    let text = String::from_utf8(post.message).unwrap();
    assert!(text.contains("Subject: lunch on thursday"), "{text}");
    assert_eq!(submissions(&store).await.len(), 1);
}
