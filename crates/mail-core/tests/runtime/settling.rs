//! A message is never sent twice and a row is never lost, whatever the server says and in
//! whatever order.
//!
//! The drains of every protocol carry out [`mail_core::runtime::sending::settle`]'s answer step by
//! step. Here a drain is carried out the same way over a real outbox, against a script of
//! outcomes (the server accepted, asked to wait, refused the password, refused for good, or the
//! person closed the app), pass after pass, and what the outbox and the drafts hold is checked
//! after each.

use jiff::{SignedDuration, Timestamp};
use mail_core::Store;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::RuntimeError;
use mail_core::runtime::pass;
use mail_core::runtime::sending::{Begun, Login, Outcome, Then, begin, recover, settle, stopped};
use mail_domain::AccountId;
use mail_domain::*;
use mail_proto::{ProtoError, Refusal};
use mail_store::outbox::Settle;
use proptest::prelude::*;
use std::collections::HashMap;
use tempfile::TempDir;

fn account() -> AccountId {
    mail_domain::id::account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000c9"))
}

fn start() -> Timestamp {
    Timestamp::from_second(1_790_000_000).unwrap()
}

#[derive(Debug, Clone, Copy)]
enum Said {
    Accepted,
    Wait,
    Password,
    Refused,
    Closed,
}

fn said() -> impl Strategy<Value = Said> {
    prop_oneof![
        4 => Just(Said::Accepted),
        2 => Just(Said::Wait),
        1 => Just(Said::Password),
        2 => Just(Said::Refused),
        1 => Just(Said::Closed),
    ]
}

fn error(said: Said) -> Option<RuntimeError> {
    match said {
        Said::Accepted => None,
        Said::Wait => Some(RuntimeError::Proto(ProtoError::Refused {
            kind: Refusal::Transient,
            text: "451 later".to_owned(),
        })),
        Said::Password => Some(RuntimeError::Proto(ProtoError::AuthRejected(
            "535".to_owned(),
        ))),
        Said::Refused => Some(RuntimeError::Proto(ProtoError::Refused {
            kind: Refusal::Permanent,
            text: "550 no".to_owned(),
        })),
        Said::Closed => Some(RuntimeError::Cancelled),
    }
}

/// `count` drafts, each queued to be sent, and the store they are in.
async fn queued(count: usize) -> (TempDir, Store, Vec<DraftId>) {
    let (dir, store) = seed::open().await;
    seed::add(&store, &account(), "me@example.test").await;
    let identity =
        seed::add_identity(&store, &account(), "me@example.test", IsDefault::Default).await;
    let mut drafts = Vec::new();
    for n in 0..count {
        let draft = Draft {
            id: DraftId::generate(),
            account: account(),
            identity,
            to: vec![Address::new("bea@example.test".parse().unwrap())],
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: format!("message {n}"),
            in_reply_to: None,
            forward_of: None,
            text: "hello\r\n".to_owned(),
            html: None,
            attachments: Vec::new(),
            receipt: ReceiptRequest::Unrequested,
            openpgp: None,
            smime: None,
            priority: Priority::Normal,
            delivery: DeliveryReport::Unrequested,
            original: None,
            automatic: false,
            state: SendState::Editing,
            updated: start(),
        };
        in_write!(store, |write| {
            mail_core::write::apply(
                &mut write,
                &account(),
                &Patch {
                    id: ChangeId::generate(),
                    changes: vec![Change::DraftUpsert(Box::new(draft.clone()))],
                },
                jiff::Timestamp::now(),
            )
            .await
            .unwrap();
            let raw =
                mail_store::blob::put(&mut write, format!("Subject: {n}\r\n\r\nhi").as_bytes())
                    .await
                    .unwrap();
            mail_core::write::enqueue(
                &mut write,
                &account(),
                RemoteIntent::Send {
                    draft: draft.id,
                    raw,
                    mail_from: "me@example.test".to_owned(),
                    rcpt_to: vec!["bea@example.test".to_owned()],
                    delivery: DeliveryReport::Unrequested,
                },
                &Patch {
                    id: ChangeId::generate(),
                    changes: Vec::new(),
                },
                None,
                start(),
            )
            .await
            .unwrap()
            .expect("a submission is always queued");
            mail_store::draft::set_state(&mut write, draft.id, &SendState::Queued, start())
                .await
                .unwrap();
        });
        drafts.push(draft.id);
    }
    (dir, store, drafts)
}

/// The entries of the outbox due at `now`, in the order they were queued.
async fn due(store: &Store, now: Timestamp) -> Vec<mail_store::outbox::Entry> {
    in_read!(store, |read| mail_store::outbox::due(
        &mut read,
        &account(),
        now
    )
    .await
    .unwrap())
}

/// The drafts whose submissions are in the outbox, however far off they are due.
async fn waiting(store: &Store) -> Vec<DraftId> {
    due(store, start() + SignedDuration::from_hours(24 * 10_000))
        .await
        .into_iter()
        .filter_map(|entry| match entry.op {
            ProtoOp::Submit { draft, .. } => Some(draft),
            _ => None,
        })
        .collect()
}

/// Whether `draft` says that it may have been sent, and waits for the person.
async fn may_have_been_sent(store: &Store, draft: DraftId) -> bool {
    let held = in_read!(store, |read| mail_core::read::draft(&mut read, draft)
        .await
        .unwrap());
    matches!(
        held.map(|draft| draft.state),
        Some(SendState::Failed { reason, retry: Retry::Unanswered })
            if reason.contains("may have been sent")
    )
}

/// What a process that ended mid-send left is settled from the store alone: an attempt begun, and
/// a draft on its way with nothing queued to send it.
#[tokio::test]
async fn what_an_ended_process_was_sending_waits_for_the_person() {
    let (_dir, store, drafts) = queued(3).await;
    let entries = due(&store, start()).await;
    begin(&store, entries[0].id, drafts[0], start())
        .await
        .unwrap();
    in_write!(store, |write| {
        mail_store::outbox::settle(&mut write, entries[1].id, Settle::Ok, start())
            .await
            .unwrap();
        mail_store::draft::set_state(&mut write, drafts[1], &SendState::Sending, start())
            .await
            .unwrap();
    });

    recover(&store, start()).await.unwrap();

    assert!(may_have_been_sent(&store, drafts[0]).await);
    assert!(may_have_been_sent(&store, drafts[1]).await);
    assert_eq!(
        waiting(&store).await,
        [drafts[2]],
        "one never begun goes as before"
    );
}

#[tokio::test]
async fn a_refused_send_is_dropped_with_its_drafts_word_of_it_or_not_at_all() {
    let (_dir, store, drafts) = queued(1).await;
    let entry = due(&store, start()).await.remove(0);
    begin(&store, entry.id, drafts[0], start()).await.unwrap();
    mail_store::testing::refuse_draft_ends(&store).await;

    let refused = Settle::Failed {
        reason: "550 no".to_owned(),
        retry: Retry::Fatal,
    };
    pass::settle(&store, &account(), entry.id, refused, start())
        .await
        .expect_err("the draft cannot be told");

    assert_eq!(waiting(&store).await, drafts);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Whatever the server says, in whatever order, over as many passes as it takes:
    ///
    /// - a message the server accepted is sent once, and its row is gone for good;
    /// - a row the server has not accepted is either still in the outbox, its draft saying it is
    ///   queued, on its way, or failing; or it was refused for good and the draft says so;
    /// - no row is gone without one of those two.
    #[test]
    fn nothing_is_sent_twice_and_no_row_is_lost(
        count in 1usize..5,
        script in proptest::collection::vec((any::<Login2>(), said()), 1..40),
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let (_dir, store, drafts) = queued(count).await;
            let mut sent: HashMap<DraftId, u32> = HashMap::new();
            let mut script = script.into_iter();
            let mut now = start();
            'passes: for _ in 0..40 {
                now += SignedDuration::from_hours(24);
                for entry in due(&store, now).await {
                    let Some((login, said)) = script.next() else { break 'passes };
                    let ProtoOp::Submit { draft, .. } = &entry.op else { unreachable!() };
                    let begun = begin(&store, entry.id, *draft, now).await.unwrap();
                    prop_assert_eq!(begun, Begun::Now, "an attempt that ended is still begun");
                    let failure = error(said);
                    let outcome = match &failure {
                        None => Outcome::Accepted,
                        Some(error) => Outcome::Refused { error, done: Vec::new(), said: String::new() },
                    };
                    let settled = settle(&entry.op, login.0, outcome);
                    for step in &settled.then {
                        match step {
                            Then::SettleRow(row) => {
                                pass::settle(&store, &account(), entry.id, row.clone(), now)
                                    .await
                                    .unwrap();
                            }
                            Then::Stopped => stopped(&store, entry.id, now).await.unwrap(),
                            Then::KeepUpload | Then::MarkParent(_) | Then::DropDraftCopies(_) => {}
                        }
                    }
                    if settled.submitted {
                        *sent.entry(*draft).or_default() += 1;
                    }
                    if settled.halt {
                        break;
                    }
                }
                check(&store, &drafts, &sent).await?;
            }
            check(&store, &drafts, &sent).await?;
            Ok::<(), TestCaseError>(())
        })?;
    }
}

/// `Login`, which has no `Arbitrary` of its own.
#[derive(Debug, Clone, Copy)]
struct Login2(Login);

impl Arbitrary for Login2 {
    type Parameters = ();
    type Strategy = BoxedStrategy<Login2>;
    fn arbitrary_with((): ()) -> Self::Strategy {
        prop_oneof![Just(Login2(Login::Apart)), Just(Login2(Login::Shared))].boxed()
    }
}

async fn check(
    store: &Store,
    drafts: &[DraftId],
    sent: &HashMap<DraftId, u32>,
) -> Result<(), TestCaseError> {
    let rows = waiting(store).await;
    for draft in drafts {
        let times = sent.get(draft).copied().unwrap_or(0);
        prop_assert!(times <= 1, "{draft} was sent {times} times");
        let in_box = rows.iter().filter(|row| *row == draft).count();
        prop_assert!(in_box <= 1, "{draft} is queued {in_box} times");
        let state = in_read!(store, |read| mail_store::draft::get(&mut read, *draft)
            .await
            .unwrap()
            .unwrap())
        .state;
        match (times, in_box, &state) {
            (1, 0, SendState::Sent { .. }) => {}
            (0, 1, SendState::Queued | SendState::Sending | SendState::Failed { .. }) => {
                if let SendState::Failed { retry, .. } = &state {
                    prop_assert!(!retry.gives_up(), "{draft} waits but is lost");
                }
            }
            (
                0,
                0,
                SendState::Failed {
                    retry: Retry::Fatal | Retry::Unanswered,
                    ..
                },
            ) => {}
            other => prop_assert!(
                false,
                "{draft}: sent {}, queued {}, {:?}",
                other.0,
                other.1,
                other.2
            ),
        }
    }
    Ok(())
}
