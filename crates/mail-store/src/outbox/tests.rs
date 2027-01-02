use std::collections::HashMap;
use std::time::Duration;

use mail_domain::{
    BlobHash, Change, ChangeId, DeliveryReport, DraftId, FollowUp, IdentityId, IsDefault,
    MailboxRef, MessageId, Missed, ReadState, RemoteRef, Retry, Star, ThreadId, UndoId,
};
use mail_logic::dispatch::{Dispatch, Place};
use mail_logic::outbox::Waits;

use super::*;
use crate::fixture::{self, at, committed, hash, id, open};
use crate::transaction::sealed::Sealed;
use crate::{Store, draft, thread};

async fn setup() -> (tempfile::TempDir, Store, AccountId, IdentityId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    let identity =
        fixture::add_identity(&store, &ada, "ada@example.test", IsDefault::Default).await;
    (dir, store, ada, identity)
}

/// Writes `count` unread messages in one new thread.
async fn thread_of(
    store: &Store,
    ada: &AccountId,
    first: u32,
    count: u32,
) -> (ThreadId, Vec<MessageId>) {
    let thread = ThreadId::generate();
    let records: Vec<_> = (first..first + count)
        .map(|n| fixture::record(ada, thread, n))
        .collect();
    fixture::put(store, &records).await;
    (thread, records.iter().map(|record| record.id).collect())
}

fn patch(changes: Vec<Change>) -> Patch {
    Patch {
        id: ChangeId::generate(),
        changes,
    }
}

fn remote(uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid,
    }
}

/// Queues marking `messages` read, with `undo`, at `now` milliseconds.
async fn queue_read(
    store: &Store,
    ada: &AccountId,
    messages: &[MessageId],
    undo: Vec<Change>,
    forward: Option<UndoId>,
    now: i64,
) -> OutboxId {
    let read = (Some(ReadState::Read), None);
    queue_flags(store, ada, messages, read, undo, forward, now).await
}

/// Queues setting `flags` on `messages`, with `undo`, at `now` milliseconds.
async fn queue_flags(
    store: &Store,
    ada: &AccountId,
    messages: &[MessageId],
    (read, star): (Option<ReadState>, Option<Star>),
    undo: Vec<Change>,
    forward: Option<UndoId>,
    now: i64,
) -> OutboxId {
    let intent = RemoteIntent::SetFlags {
        messages: messages.to_vec(),
        read,
        star,
    };
    let op = ProtoOp::SetFlags {
        remotes: Vec::new(),
        read,
        star,
    };
    let undo = patch(undo);
    let (id, _) = committed!(store, w => enqueue(&mut w, &Queued {
        account: ada,
        op: &op,
        intent: &intent,
        raw: None,
        messages,
        undo: &undo,
        undo_blobs: &[],
        forward,
        now: at(now),
    })
    .await
    .unwrap());
    id
}

pub(crate) async fn enqueue_submit(store: &Store, ada: &AccountId, draft: DraftId) -> OutboxId {
    let raw = BlobHash::of(b"the message as sent");
    let intent = RemoteIntent::Send {
        draft,
        raw,
        mail_from: "ada@example.test".to_owned(),
        rcpt_to: vec!["bob@example.test".to_owned()],
        delivery: DeliveryReport::Unrequested,
    };
    let op = mail_logic::dispatch::unaddressed(&intent).unwrap();
    let undo = patch(Vec::new());
    let (id, _) = committed!(store, w => {
        fixture::blob(&mut w, hash(7)).await;
        enqueue(&mut w, &Queued {
            account: ada,
            op: &op,
            intent: &intent,
            raw: Some(hash(7)),
            messages: &[],
            undo: &undo,
            undo_blobs: &[],
            forward: None,
            now: at(1_000),
        })
        .await
        .unwrap()
    });
    id
}

fn copy_intent(draft: DraftId, ada: &AccountId, keep: bool) -> RemoteIntent {
    let mailbox = MailboxRef {
        account: ada.clone(),
        path: "Drafts".to_owned(),
    };
    let message_id = "draft@example.test".to_owned();
    if keep {
        RemoteIntent::KeepDraft {
            draft,
            mailbox,
            message_id,
        }
    } else {
        RemoteIntent::DropDraft {
            draft,
            mailbox,
            message_id,
        }
    }
}

async fn enqueue_copy(
    store: &Store,
    ada: &AccountId,
    draft: DraftId,
    keep: bool,
    now: i64,
) -> OutboxId {
    let intent = copy_intent(draft, ada, keep);
    let op = mail_logic::dispatch::unaddressed(&intent).unwrap();
    let undo = patch(Vec::new());
    let (id, _) = committed!(store, w => enqueue(&mut w, &Queued {
        account: ada,
        op: &op,
        intent: &intent,
        raw: None,
        messages: &[],
        undo: &undo,
        undo_blobs: &[],
        forward: None,
        now: at(now),
    })
    .await
    .unwrap());
    id
}

pub(crate) async fn enqueue_keep(
    store: &Store,
    ada: &AccountId,
    draft: DraftId,
    now: i64,
) -> OutboxId {
    enqueue_copy(store, ada, draft, true, now).await
}

pub(crate) async fn enqueue_drop(store: &Store, ada: &AccountId, draft: DraftId) -> OutboxId {
    enqueue_copy(store, ada, draft, false, 1_000).await
}

async fn settle_as(store: &Store, id: OutboxId, how: Settle, now: i64) -> (Settled, crate::Topics) {
    committed!(store, w => settle(&mut w, id, how, at(now)).await.unwrap())
}

async fn column<T>(store: &Store, sql: &'static str, id: OutboxId) -> T
where
    T: Send + Unpin,
    (T,): for<'r> sqlx::FromRow<'r, sqlx::sqlite::SqliteRow>,
{
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar(sql)
        .bind(id.as_i64())
        .fetch_one(read.connection())
        .await
        .unwrap()
}

async fn unread(store: &Store, thread: ThreadId) -> u32 {
    let mut read = store.read().await.unwrap();
    thread::get(&mut read, thread)
        .await
        .unwrap()
        .unwrap()
        .unread_count
}

async fn read_state(store: &Store, id: MessageId) -> ReadState {
    let mut read = store.read().await.unwrap();
    message::get(&mut read, id)
        .await
        .unwrap()
        .unwrap()
        .record
        .read
}

fn unread_undo(messages: &[MessageId]) -> Vec<Change> {
    messages
        .iter()
        .map(|id| Change::MessageRead(*id, ReadState::Unread))
        .collect()
}

#[tokio::test]
async fn an_entry_is_queued_with_its_columns_lifted_and_read_back_in_order() {
    let (_dir, store, ada, identity) = setup().await;
    let (thread, messages) = thread_of(&store, &ada, 1, 2).await;
    let draft = fixture::draft(&ada, identity, "d", 1);
    committed!(store, w => draft::put(&mut w, &draft).await.unwrap());
    let first = queue_read(&store, &ada, &messages, unread_undo(&messages), None, 1_000).await;
    let submit = enqueue_submit(&store, &ada, draft.id).await;
    let kind: String = column(&store, "SELECT kind FROM outbox WHERE id = ?", first).await;
    assert_eq!(kind, "set_flags");
    let kind: String = column(&store, "SELECT kind FROM outbox WHERE id = ?", submit).await;
    assert_eq!(kind, "submit");
    let lifted: Vec<u8> = column(&store, "SELECT draft FROM outbox WHERE id = ?", submit).await;
    assert_eq!(lifted, draft.id.as_uuid().as_bytes().to_vec());
    let raw: Vec<u8> = column(&store, "SELECT raw FROM outbox WHERE id = ?", submit).await;
    assert_eq!(raw, hash(7).as_bytes().to_vec());

    let mut read = store.read().await.unwrap();
    let entries = due(&mut read, &ada, at(1_000)).await.unwrap();
    assert_eq!(
        entries.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![first, submit]
    );
    assert_eq!(
        entries[0].messages, messages,
        "the messages keep the order they were named in"
    );
    assert_eq!(entries[0].attempts, 0);
    assert_eq!(entries[0].next_attempt, at(1_000));
    assert_eq!(entries[0].created, at(1_000));
    assert!(matches!(entries[1].op, ProtoOp::Submit { .. }));
    let expected: Vec<Pending> = messages
        .iter()
        .map(|message| Pending {
            message: *message,
            outbox: first,
            changes: vec![Change::MessageRead(*message, ReadState::Read)],
        })
        .collect();
    let mut found = pending_for_thread(&mut read, thread).await.unwrap();
    found.sort_by_key(|pending| pending.message);
    let mut expected = expected;
    expected.sort_by_key(|pending| pending.message);
    assert_eq!(found, expected);
}

#[tokio::test]
async fn queueing_says_the_outbox_and_the_threads_of_the_messages_changed() {
    let (_dir, store, ada, _identity) = setup().await;
    let (thread, messages) = thread_of(&store, &ada, 1, 1).await;
    let intent = RemoteIntent::SetFlags {
        messages: messages.clone(),
        read: None,
        star: Some(Star::Starred),
    };
    let op = ProtoOp::SetFlags {
        remotes: Vec::new(),
        read: None,
        star: Some(Star::Starred),
    };
    let undo = patch(Vec::new());
    let (_, topics) = committed!(store, w => enqueue(&mut w, &Queued {
        account: &ada,
        op: &op,
        intent: &intent,
        raw: None,
        messages: &messages,
        undo: &undo,
        undo_blobs: &[],
        forward: None,
        now: at(1),
    })
    .await
    .unwrap());
    assert!(topics.areas.contains(Areas::OUTBOX));
    assert!(topics.threads.contains(&thread));
    assert!(!topics.threads.contains(&ThreadId::generate()));
}

/// A submission with no draft row behind it (a redirect, a receipt, an answer to an invitation)
/// is queued under its id all the same.
#[tokio::test]
async fn a_submission_with_no_draft_row_is_queued_under_its_id() {
    let (_dir, store, ada, _identity) = setup().await;
    let intent = RemoteIntent::Send {
        draft: DraftId::generate(),
        raw: BlobHash::of(b"another message as sent"),
        mail_from: "ada@example.test".to_owned(),
        rcpt_to: Vec::new(),
        delivery: DeliveryReport::Unrequested,
    };
    let op = mail_logic::dispatch::unaddressed(&intent).unwrap();
    let undo = patch(Vec::new());
    let mut write = store.write().await.unwrap();
    let queued = enqueue(
        &mut write,
        &Queued {
            account: &ada,
            op: &op,
            intent: &intent,
            raw: None,
            messages: &[],
            undo: &undo,
            undo_blobs: &[],
            forward: None,
            now: at(1),
        },
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    let mut read = store.read().await.unwrap();
    assert!(get(&mut read, queued).await.unwrap().is_some(), "queued");
}

#[tokio::test]
async fn what_is_due_is_what_is_due_and_in_the_order_it_was_queued() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 3).await;
    let first = queue_read(&store, &ada, &messages[..1], Vec::new(), None, 1_000).await;
    let second = queue_read(&store, &ada, &messages[1..2], Vec::new(), None, 1_000).await;
    let later = queue_read(&store, &ada, &messages[2..], Vec::new(), None, 9_000).await;
    let ids = |entries: Vec<Entry>| entries.iter().map(|entry| entry.id).collect::<Vec<_>>();
    let mut read = store.read().await.unwrap();
    assert_eq!(
        ids(due(&mut read, &ada, at(999)).await.unwrap()),
        Vec::<OutboxId>::new()
    );
    assert_eq!(
        ids(due(&mut read, &ada, at(1_000)).await.unwrap()),
        vec![first, second]
    );
    assert_eq!(
        ids(due(&mut read, &ada, at(9_000)).await.unwrap()),
        vec![first, second, later]
    );
    assert_eq!(
        next_fresh(&mut read, &ada, at(1_000)).await.unwrap(),
        Some(at(9_000))
    );
    assert_eq!(next_fresh(&mut read, &ada, at(9_000)).await.unwrap(), None);
}

#[tokio::test]
async fn confirming_an_entry_drops_it_and_what_it_held_and_hands_back_its_operation() {
    let (_dir, store, ada, _identity) = setup().await;
    let (thread, messages) = thread_of(&store, &ada, 1, 1).await;
    let id = queue_read(&store, &ada, &messages, unread_undo(&messages), None, 1_000).await;
    let (settled, topics) = settle_as(&store, id, Settle::Ok, 2_000).await;
    assert!(matches!(settled, Settled::Done(ProtoOp::SetFlags { .. })));
    assert!(topics.areas.contains(Areas::OUTBOX));
    assert!(
        topics.threads.contains(&thread),
        "the pending change shown in the list is gone"
    );
    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, id).await.unwrap(), None);
    assert!(
        pending_for_thread(&mut read, thread)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(dispatch_scope(&mut read, id).await.unwrap().is_empty());
    drop(read);
    let (again, topics) = settle_as(&store, id, Settle::Ok, 3_000).await;
    assert_eq!(
        again,
        Settled::Gone,
        "an entry settled twice, or taken out while it ran"
    );
    assert!(topics.is_empty());
}

#[tokio::test]
async fn a_failure_that_can_be_retried_waits_the_backoff_and_remembers_why() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 1).await;
    let id = queue_read(&store, &ada, &messages, Vec::new(), None, 1_000).await;
    let failed = |retry| Settle::Failed {
        reason: "connection reset".to_owned(),
        retry,
    };

    let (first, _) = settle_as(&store, id, failed(Retry::Now), 10_000).await;
    assert_eq!(
        first,
        Settled::Retrying { at: at(11_000) },
        "1 s after the first"
    );
    let (second, _) = settle_as(&store, id, failed(Retry::Now), 20_000).await;
    assert_eq!(
        second,
        Settled::Retrying { at: at(22_000) },
        "2 s after the second"
    );
    let (asked, _) = settle_as(
        &store,
        id,
        failed(Retry::After(Duration::from_secs(600))),
        30_000,
    )
    .await;
    assert_eq!(
        asked,
        Settled::Retrying { at: at(630_000) },
        "the delay asked for is a floor"
    );

    let mut read = store.read().await.unwrap();
    let entry = get(&mut read, id).await.unwrap().unwrap();
    assert_eq!(entry.attempts, 3);
    assert_eq!(entry.next_attempt, at(630_000));
    assert_eq!(entry.last_error.as_deref(), Some("connection reset"));
    assert!(due(&mut read, &ada, at(629_999)).await.unwrap().is_empty());
    assert_eq!(due(&mut read, &ada, at(630_000)).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_failure_the_person_must_answer_parks_the_entry_for_a_day_without_a_new_attempt() {
    let (_dir, store, ada, _identity) = setup().await;
    let (thread, messages) = thread_of(&store, &ada, 1, 1).await;
    let id = queue_read(&store, &ada, &messages, unread_undo(&messages), None, 1_000).await;
    for retry in [Retry::NeedsReauth, Retry::NeedsGrant] {
        let (parked, _) = settle_as(
            &store,
            id,
            Settle::Failed {
                reason: "token revoked".to_owned(),
                retry,
            },
            10_000,
        )
        .await;
        assert_eq!(
            parked,
            Settled::Parked {
                until: at(10_000 + 24 * 3_600_000)
            }
        );
    }
    let mut read = store.read().await.unwrap();
    let entry = get(&mut read, id).await.unwrap().unwrap();
    assert_eq!(entry.attempts, 0);
    assert_eq!(entry.last_error.as_deref(), Some("token revoked"));
    assert_eq!(
        pending_for_thread(&mut read, thread).await.unwrap().len(),
        1,
        "the change is not wrong, the credential is: it stays pending"
    );
}

/// Signing in is what a parked entry waited for. One backed off before it was parked is parked
/// all the same; one never tried keeps its time, as a message to be sent later does.
#[tokio::test]
async fn signing_in_makes_what_was_parked_due_and_nothing_else() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 2).await;
    let parked = queue_read(&store, &ada, &messages[..1], Vec::new(), None, 1_000).await;
    let later = queue_read(&store, &ada, &messages[1..], Vec::new(), None, 9_000_000).await;
    let failed = |retry| Settle::Failed {
        reason: "token revoked".to_owned(),
        retry,
    };
    settle_as(&store, parked, failed(Retry::Now), 2_000).await;
    settle_as(&store, parked, failed(Retry::NeedsReauth), 10_000).await;

    committed!(store, w => unpark(&mut w, &ada, at(20_000)).await.unwrap());

    let mut read = store.read().await.unwrap();
    let due: Vec<_> = due(&mut read, &ada, at(20_000))
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(due, vec![parked]);
    let waits = get(&mut read, later).await.unwrap().unwrap();
    assert_eq!(waits.next_attempt, at(9_000_000));
}

/// A move whose answer was lost and that then waits on a sign-in may have reached the server, so
/// undoing it must not drop it here alone.
#[tokio::test]
async fn an_entry_tried_before_it_was_parked_is_not_withdrawn() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 1).await;
    let act = UndoId::from_uuid(uuid::Uuid::from_u128(5));
    let id = queue_read(&store, &ada, &messages, Vec::new(), Some(act), 1_000).await;
    for retry in [Retry::Now, Retry::NeedsReauth] {
        let failed = Settle::Failed {
            reason: "no answer".to_owned(),
            retry,
        };
        settle_as(&store, id, failed, 2_000).await;
    }
    let taken = committed!(store, w => withdraw(&mut w, act, at(3_000)).await.unwrap());
    assert_eq!(taken.0, None);
    let mut read = store.read().await.unwrap();
    let entry = get(&mut read, id).await.unwrap().unwrap();
    assert_eq!((entry.attempts, entry.waits), (1, Waits::Person));
}

#[tokio::test]
async fn a_refusal_for_good_puts_back_the_undo_and_drops_the_entry() {
    let (_dir, store, ada, _identity) = setup().await;
    let (thread, messages) = thread_of(&store, &ada, 1, 2).await;
    committed!(store, w => message::set_read(&mut w, &messages, ReadState::Read).await.unwrap());
    assert_eq!(unread(&store, thread).await, 0);
    let id = queue_read(&store, &ada, &messages, unread_undo(&messages), None, 1_000).await;

    let (settled, topics) = settle_as(
        &store,
        id,
        Settle::Failed {
            reason: "refused".to_owned(),
            retry: Retry::Fatal,
        },
        2_000,
    )
    .await;
    assert_eq!(settled, Settled::Undone(Undone::default()));
    assert!(topics.threads.contains(&thread));
    assert_eq!(unread(&store, thread).await, 2);
    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, id).await.unwrap(), None);
    assert!(
        pending_for_thread(&mut read, thread)
            .await
            .unwrap()
            .is_empty()
    );
}

/// An archive refused brings back the reminder it ended, its undo refused ends it again, and
/// neither touches one the person set since.
#[tokio::test]
async fn a_refusal_puts_back_a_reminder_but_not_over_one_set_since() {
    let (_dir, store, ada, _identity) = setup().await;
    let (thread, messages) = thread_of(&store, &ada, 1, 1).await;
    let (set, due) = (at(1_000), at(5_000));
    let returned = FollowUp::Returned { at: due, set };
    let newer = FollowUp::Until {
        at: at(9_000),
        set: due,
    };
    for (held, before, after) in [
        (FollowUp::Inactive, returned, returned),
        (returned, FollowUp::Inactive, FollowUp::Inactive),
        (newer, returned, newer),
        (newer, FollowUp::Inactive, newer),
    ] {
        committed!(store, w => thread::set_follow_up(&mut w, thread, held).await.unwrap());
        let undo = vec![Change::ThreadFollowUp(thread, before)];
        let id = queue_read(&store, &ada, &messages, undo, None, 1_000).await;
        let refused = Settle::Failed {
            reason: "refused".to_owned(),
            retry: Retry::Fatal,
        };
        settle_as(&store, id, refused, 2_000).await;
        let mut read = store.read().await.unwrap();
        let row = thread::get(&mut read, thread).await.unwrap().unwrap();
        assert_eq!(row.follow_up, after, "{held:?}, put back to {before:?}");
    }
}

#[tokio::test]
async fn a_refusal_after_part_was_done_puts_back_only_the_rest() {
    let (_dir, store, ada, _identity) = setup().await;
    let (thread, messages) = thread_of(&store, &ada, 1, 2).await;
    committed!(store, w => message::set_read(&mut w, &messages, ReadState::Read).await.unwrap());
    let id = queue_read(&store, &ada, &messages, unread_undo(&messages), None, 1_000).await;
    settle_as(
        &store,
        id,
        Settle::InPart {
            reason: "over quota".to_owned(),
            done: vec![messages[0]],
        },
        2_000,
    )
    .await;
    assert_eq!(
        read_state(&store, messages[0]).await,
        ReadState::Read,
        "the server has it"
    );
    assert_eq!(read_state(&store, messages[1]).await, ReadState::Unread);
    assert_eq!(unread(&store, thread).await, 1);
}

#[tokio::test]
async fn what_a_server_refused_is_kept_until_it_is_put_away() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 1).await;
    let kept = async || {
        let mut read = store.read().await.unwrap();
        crate::not_done::list(&mut read).await.unwrap()
    };
    let refused = |retry| Settle::Failed {
        reason: "read-only".to_owned(),
        retry,
    };
    // That it was read is marked by mailo itself: no news where it cannot be.
    let id = queue_read(&store, &ada, &messages, unread_undo(&messages), None, 1_000).await;
    settle_as(&store, id, refused(Retry::Fatal), 1_500).await;
    assert_eq!(kept().await, []);
    let starred = (None, Some(Star::Starred));
    let unstar = vec![Change::MessageStar(messages[0], Star::Unstarred)];
    let id = queue_flags(&store, &ada, &messages, starred, unstar, None, 1_600).await;
    settle_as(&store, id, refused(Retry::Now), 2_000).await;
    assert_eq!(kept().await, [], "still to be tried");
    settle_as(&store, id, refused(Retry::Fatal), 3_000).await;
    let [one] = &kept().await[..] else {
        panic!("one kept");
    };
    assert_eq!((one.why.as_str(), one.at), ("read-only", at(3_000)));
    assert_eq!(one.account, ada);
    assert!(one.subject.is_some());
    committed!(store, w => crate::not_done::remove(&mut w, one.id).await.unwrap());
    assert_eq!(kept().await, []);
}

#[tokio::test]
async fn an_undo_refreshes_each_thread_once_however_many_messages_it_touches() {
    let (_dir, store, ada, _identity) = setup().await;
    let (first, in_first) = thread_of(&store, &ada, 1, 2).await;
    let (second, in_second) = thread_of(&store, &ada, 3, 1).await;
    let all: Vec<MessageId> = in_first.iter().chain(&in_second).copied().collect();
    committed!(store, w => message::set_read(&mut w, &all, ReadState::Read).await.unwrap());
    let id = queue_read(&store, &ada, &all, unread_undo(&all), None, 1_000).await;
    committed!(store, w => {
        sqlx::query("CREATE TABLE refreshed (thread BLOB NOT NULL)")
            .execute(w.connection())
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER refreshed_once AFTER UPDATE ON thread BEGIN INSERT INTO refreshed VALUES (new.id); END")
            .execute(w.connection())
            .await
            .unwrap();
    });

    settle_as(
        &store,
        id,
        Settle::Failed {
            reason: "no".to_owned(),
            retry: Retry::Fatal,
        },
        2_000,
    )
    .await;
    let mut read = store.read().await.unwrap();
    for thread in [first, second] {
        let refreshes: i64 = sqlx::query_scalar("SELECT count(*) FROM refreshed WHERE thread = ?")
            .bind(crate::codec::id_blob(thread.as_uuid()))
            .fetch_one(read.connection())
            .await
            .unwrap();
        assert_eq!(
            refreshes, 1,
            "one recompute for the thread, not one per change"
        );
    }
}

#[tokio::test]
async fn an_undo_of_things_gone_since_is_passed_over_and_a_whole_message_is_handed_back() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 1).await;
    let gone_message = MessageId::generate();
    let gone_label = mail_domain::LabelId::generate();
    let gone_thread = ThreadId::generate();
    let draft = mail_domain::Draft::blank(
        &fixture::identity(&ada, "ada@example.test", IsDefault::Default),
        at(1),
    );
    let undo = vec![
        Change::MessageRead(gone_message, ReadState::Unread),
        Change::MessageLabel(messages[0], gone_label, mail_domain::Membership::In),
        Change::MessageLabel(gone_message, gone_label, mail_domain::Membership::In),
        Change::ThreadMute(gone_thread, mail_domain::Mute::Muted),
        Change::DraftDelete(DraftId::generate()),
        Change::MessageDelete(MessageId::generate()),
        Change::DraftUpsert(Box::new(draft)),
    ];
    let id = queue_read(&store, &ada, &messages, undo, None, 1_000).await;
    let (settled, _) = settle_as(
        &store,
        id,
        Settle::Failed {
            reason: "no".to_owned(),
            retry: Retry::Fatal,
        },
        2_000,
    )
    .await;
    let Settled::Undone(undone) = settled else {
        panic!("{settled:?}");
    };
    assert_eq!(undone.left.len(), 1);
    assert!(matches!(undone.left[0], Change::DraftUpsert(_)));
}

#[tokio::test]
async fn an_act_takes_back_its_own_entry_and_no_other() {
    let (_dir, store, ada, _identity) = setup().await;
    let (thread, messages) = thread_of(&store, &ada, 1, 2).await;
    committed!(store, w => message::set_read(&mut w, &messages, ReadState::Read).await.unwrap());
    let act = UndoId::generate();
    let mine = queue_read(
        &store,
        &ada,
        &messages[..1],
        unread_undo(&messages[..1]),
        Some(act),
        1_000,
    )
    .await;
    let other = queue_read(
        &store,
        &ada,
        &messages[1..],
        unread_undo(&messages[1..]),
        Some(UndoId::generate()),
        1_000,
    )
    .await;

    let (withdrawn, topics) =
        committed!(store, w => withdraw(&mut w, act, at(2_000)).await.unwrap());
    assert_eq!(withdrawn, Some(Undone::default()));
    assert!(topics.threads.contains(&thread));
    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, mine).await.unwrap(), None);
    assert!(get(&mut read, other).await.unwrap().is_some());
    drop(read);
    assert_eq!(read_state(&store, messages[0]).await, ReadState::Unread);
    assert_eq!(read_state(&store, messages[1]).await, ReadState::Read);

    let (nothing, _) = committed!(store, w => withdraw(&mut w, act, at(3_000)).await.unwrap());
    assert_eq!(nothing, None, "it is gone");
}

#[tokio::test]
async fn an_entry_the_server_has_been_tried_with_stays() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 1).await;
    let act = UndoId::generate();
    let id = queue_read(&store, &ada, &messages, Vec::new(), Some(act), 1_000).await;
    settle_as(
        &store,
        id,
        Settle::Failed {
            reason: "reset".to_owned(),
            retry: Retry::Now,
        },
        2_000,
    )
    .await;
    let (withdrawn, _) = committed!(store, w => withdraw(&mut w, act, at(3_000)).await.unwrap());
    assert_eq!(withdrawn, None);
    let mut read = store.read().await.unwrap();
    assert!(get(&mut read, id).await.unwrap().is_some());
}

#[tokio::test]
async fn an_undo_that_cannot_be_read_is_an_error_the_caller_sees_and_changes_nothing() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 1).await;
    let act = UndoId::generate();
    let id = queue_read(&store, &ada, &messages, Vec::new(), Some(act), 1_000).await;
    committed!(store, w => {
        sqlx::query("UPDATE outbox SET undo = 'not a patch' WHERE id = ?")
            .bind(id.as_i64())
            .execute(w.connection())
            .await
            .unwrap();
    });

    let mut write = store.write().await.unwrap();
    let withdrawn = withdraw(&mut write, act, at(2_000)).await;
    assert!(
        matches!(
            withdrawn,
            Err(StoreError::Unreadable {
                what: "outbox undo",
                ..
            })
        ),
        "{withdrawn:?}"
    );
    let refused = settle(
        &mut write,
        id,
        Settle::Failed {
            reason: "no".to_owned(),
            retry: Retry::Fatal,
        },
        at(2_000),
    )
    .await;
    assert!(
        matches!(refused, Err(StoreError::Unreadable { .. })),
        "{refused:?}"
    );
    drop(write);
    let mut read = store.read().await.unwrap();
    assert!(
        get(&mut read, id).await.unwrap().is_some(),
        "the entry is still there"
    );
}

/// The draft edited again while its upload waits for a sign-in waits for the same sign-in.
#[tokio::test]
async fn a_new_upload_in_the_place_of_a_parked_one_is_due_once_signed_in() {
    let (_dir, store, ada, identity) = setup().await;
    let draft = fixture::draft(&ada, identity, "d", 1);
    committed!(store, w => draft::put(&mut w, &draft).await.unwrap());
    let old = enqueue_keep(&store, &ada, draft.id, 5_000).await;
    let failed = |retry| Settle::Failed {
        reason: "refused".to_owned(),
        retry,
    };
    settle_as(&store, old, failed(Retry::Now), 5_000).await;
    settle_as(&store, old, failed(Retry::NeedsReauth), 6_000).await;
    let new = enqueue_keep(&store, &ada, draft.id, 7_000).await;

    committed!(store, w => unpark(&mut w, &ada, at(8_000)).await.unwrap());

    let mut read = store.read().await.unwrap();
    let entry = get(&mut read, new).await.unwrap().unwrap();
    assert_eq!(entry.next_attempt, at(8_000));
}

#[tokio::test]
async fn a_new_upload_of_a_draft_takes_the_place_of_the_one_before_and_its_backoff() {
    let (_dir, store, ada, identity) = setup().await;
    let draft = fixture::draft(&ada, identity, "d", 1);
    committed!(store, w => draft::put(&mut w, &draft).await.unwrap());
    let old = enqueue_keep(&store, &ada, draft.id, 5_000).await;
    settle_as(
        &store,
        old,
        Settle::Failed {
            reason: "refused".to_owned(),
            retry: Retry::Now,
        },
        5_000,
    )
    .await;

    let new = enqueue_keep(&store, &ada, draft.id, 5_500).await;
    let mut read = store.read().await.unwrap();
    let entry = get(&mut read, new).await.unwrap().unwrap();
    assert_eq!(
        entry.attempts, 1,
        "a server that refuses uploads is not asked at every autosave"
    );
    assert_eq!(entry.next_attempt, at(6_000));
    assert!(get(&mut read, old).await.unwrap().unwrap().superseded);
    let ids: Vec<OutboxId> = due(&mut read, &ada, at(100_000))
        .await
        .unwrap()
        .iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(ids, vec![new], "the old one is not offered again");
    assert_eq!(superseded(&mut read, &ada).await.unwrap(), vec![old]);
    drop(read);

    let (dropped, _) = committed!(store, w => drop_superseded(&mut w, &ada, &[old]).await.unwrap());
    assert_eq!(dropped, 0, "one a drain has under way settles itself");
    let (settled_old, _) = settle_as(&store, old, Settle::Ok, 7_000).await;
    assert_eq!(
        settled_old,
        Settled::Superseded,
        "it ran to its end and settles into nothing"
    );
    let (dropped, _) = committed!(store, w => drop_superseded(&mut w, &ada, &[]).await.unwrap());
    assert_eq!(dropped, 0);
}

#[tokio::test]
async fn an_upload_that_waits_is_hastened_and_goes_with_its_draft_s_sending() {
    let (_dir, store, ada, identity) = setup().await;
    let draft = fixture::draft(&ada, identity, "d", 1);
    committed!(store, w => draft::put(&mut w, &draft).await.unwrap());
    let keep = enqueue_keep(&store, &ada, draft.id, 5_000).await;
    let mut read = store.read().await.unwrap();
    let waits = async |read: &mut crate::Read, now| {
        upload_waits(read, &ada, draft.id, at(now)).await.unwrap()
    };
    assert!(waits(&mut read, 4_999).await);
    assert!(!waits(&mut read, 5_000).await, "it is due");
    drop(read);

    let ((), topics) =
        committed!(store, w => hasten_uploads(&mut w, &ada, at(2_000)).await.unwrap());
    assert!(topics.areas.contains(Areas::OUTBOX));
    let mut read = store.read().await.unwrap();
    let entry = get(&mut read, keep).await.unwrap().unwrap();
    assert_eq!(entry.next_attempt, at(2_000));
    drop(read);

    let submit = enqueue_submit(&store, &ada, draft.id).await;
    let mut read = store.read().await.unwrap();
    let ids: Vec<OutboxId> = due(&mut read, &ada, at(100_000))
        .await
        .unwrap()
        .iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(ids, vec![submit], "what is sent is no draft to put up");
}

#[tokio::test]
async fn an_upload_a_server_refused_waits_out_its_time_however_it_is_hastened() {
    let (_dir, store, ada, identity) = setup().await;
    let draft = fixture::draft(&ada, identity, "d", 1);
    committed!(store, w => draft::put(&mut w, &draft).await.unwrap());
    let keep = enqueue_keep(&store, &ada, draft.id, 1_000).await;
    let how = Settle::Failed {
        retry: Retry::Now,
        reason: "no".to_owned(),
    };
    settle_as(&store, keep, how, 1_000).await;
    let next = async || {
        let mut read = store.read().await.unwrap();
        get(&mut read, keep).await.unwrap().unwrap().next_attempt
    };
    let owed = next().await;
    assert!(owed > at(1_000));
    committed!(store, w => hasten_uploads(&mut w, &ada, at(1_001)).await.unwrap());
    assert_eq!(next().await, owed);
}

#[tokio::test]
async fn a_superseded_entry_nobody_is_running_is_dropped() {
    let (_dir, store, ada, identity) = setup().await;
    let draft = fixture::draft(&ada, identity, "d", 1);
    committed!(store, w => draft::put(&mut w, &draft).await.unwrap());
    let old = enqueue_keep(&store, &ada, draft.id, 1_000).await;
    let new = enqueue_keep(&store, &ada, draft.id, 2_000).await;
    let (dropped, topics) =
        committed!(store, w => drop_superseded(&mut w, &ada, &[]).await.unwrap());
    assert_eq!(dropped, 1);
    assert!(topics.areas.contains(Areas::OUTBOX));
    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, old).await.unwrap(), None);
    assert!(get(&mut read, new).await.unwrap().is_some());
}

#[tokio::test]
async fn an_entry_is_addressed_as_the_dispatch_rules_say_given_where_its_messages_are() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 1).await;
    let first = queue_read(&store, &ada, &messages, Vec::new(), None, 1_000).await;
    let second = queue_read(&store, &ada, &messages, Vec::new(), None, 1_000).await;
    let mut read = store.read().await.unwrap();

    assert_eq!(
        dispatch_scope(&mut read, second).await.unwrap(),
        messages,
        "named once"
    );
    let held = HashMap::from([(messages[0], Place::At(vec![remote(7)]))]);
    let sent = dispatch(&mut read, first, &places_of(&held)).await.unwrap();
    assert_eq!(
        sent,
        Dispatch::Send(ProtoOp::SetFlags {
            remotes: vec![remote(7)],
            read: Some(ReadState::Read),
            star: None,
        })
    );

    let nowhere = HashMap::from([(messages[0], Place::At(Vec::new()))]);
    assert_eq!(
        dispatch(&mut read, first, &places_of(&nowhere))
            .await
            .unwrap(),
        Dispatch::Wait
    );
    assert_eq!(
        dispatch(&mut read, second, &places_of(&nowhere))
            .await
            .unwrap(),
        Dispatch::Wait,
        "behind an earlier one that waits on the same message"
    );

    let gone: HashMap<MessageId, Place> = HashMap::new();
    assert_eq!(
        dispatch(&mut read, first, &places_of(&gone)).await.unwrap(),
        Dispatch::Moot
    );
    assert_eq!(
        dispatch(&mut read, OutboxId::from_i64(999), &places_of(&gone))
            .await
            .unwrap(),
        Dispatch::Wait,
        "an entry that is not queued has nothing to send"
    );
}

#[tokio::test]
async fn the_blobs_an_undo_restores_are_kept_with_the_entry_and_go_with_it() {
    let (_dir, store, ada, _identity) = setup().await;
    let (_, messages) = thread_of(&store, &ada, 1, 1).await;
    let intent = RemoteIntent::SetFlags {
        messages: messages.clone(),
        read: Some(ReadState::Read),
        star: None,
    };
    let op = ProtoOp::SetFlags {
        remotes: Vec::new(),
        read: Some(ReadState::Read),
        star: None,
    };
    let undo = patch(Vec::new());
    let kept = [hash(3), hash(4)];
    let (id, _) = committed!(store, w => {
        for blob in kept {
            fixture::blob(&mut w, blob).await;
        }
        enqueue(&mut w, &Queued {
            account: &ada,
            op: &op,
            intent: &intent,
            raw: None,
            messages: &messages,
            undo: &undo,
            undo_blobs: &kept,
            forward: None,
            now: at(1),
        })
        .await
        .unwrap()
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(undo_blobs(&mut read, id).await.unwrap(), kept.to_vec());
    drop(read);
    settle_as(&store, id, Settle::Ok, 2).await;
    let mut read = store.read().await.unwrap();
    assert!(undo_blobs(&mut read, id).await.unwrap().is_empty());
}

#[tokio::test]
async fn queued_folder_work_is_listed_in_queue_order() {
    let (_dir, store, ada, _identity) = setup().await;
    committed!(store, w => crate::folder::put(&mut w, &ada, &fixture::folder(&ada, "Old", None)).await.unwrap());
    let works = [
        mail_domain::FolderWork::Create {
            path: "New".to_owned(),
        },
        mail_domain::FolderWork::Rename {
            from: "Old".to_owned(),
            to: "Older".to_owned(),
        },
    ];
    let undo = patch(Vec::new());
    let mut ids = Vec::new();
    for work in &works {
        let intent = RemoteIntent::Folder(work.clone());
        let op = mail_logic::dispatch::unaddressed(&intent).unwrap();
        let (id, _) = committed!(store, w => enqueue(&mut w, &Queued {
            account: &ada,
            op: &op,
            intent: &intent,
            raw: None,
            messages: &[],
            undo: &undo,
            undo_blobs: &[],
            forward: None,
            now: at(1),
        })
        .await
        .unwrap());
        ids.push(id);
    }
    let mut read = store.read().await.unwrap();
    assert_eq!(folder_work(&mut read, &ada).await.unwrap(), works.to_vec());
    let lifted: Option<i64> =
        column(&store, "SELECT folder FROM outbox WHERE id = ?", ids[1]).await;
    assert!(lifted.is_some(), "the folder it is about is a column");
    let missing: Option<i64> =
        column(&store, "SELECT folder FROM outbox WHERE id = ?", ids[0]).await;
    assert_eq!(missing, None, "a folder not made yet is none");
}

/// An account with `INBOX` and `Archive`, and three messages: `[0]` addressed in `INBOX` and
/// `Archive`, `[1]` addressed in `INBOX` only, `[2]` held here alone.
async fn resolving() -> (tempfile::TempDir, Store, AccountId, Vec<MessageId>) {
    let (dir, store, ada, _identity) = setup().await;
    fixture::folders(&store, &ada, &["INBOX", "Archive"]).await;
    let (_, messages) = thread_of(&store, &ada, 1, 3).await;
    let at_archive = RemoteRef::Imap {
        mailbox: "Archive".to_owned(),
        uidvalidity: 1,
        uid: 1,
    };
    committed!(store, w => {
        crate::remote::put(&mut w, &ada, &remote(1), messages[0]).await.unwrap();
        crate::remote::put(&mut w, &ada, &at_archive, messages[0]).await.unwrap();
        crate::remote::put(&mut w, &ada, &remote(2), messages[1]).await.unwrap();
    });
    (dir, store, ada, messages)
}

async fn resolved(
    store: &Store,
    ada: &AccountId,
    intent: &RemoteIntent,
) -> Option<(ProtoOp, Vec<MessageId>)> {
    let mut read = store.read().await.unwrap();
    resolve(&mut read, ada, intent).await.unwrap()
}

#[tokio::test]
async fn an_intent_on_messages_is_pointed_at_the_addresses_of_those_the_server_holds() {
    let (_dir, store, ada, messages) = resolving().await;
    let at_archive = RemoteRef::Imap {
        mailbox: "Archive".to_owned(),
        uidvalidity: 1,
        uid: 1,
    };
    let intent = RemoteIntent::SetFlags {
        // One held here alone, one named twice.
        messages: vec![messages[2], messages[0], messages[1], messages[0]],
        read: Some(ReadState::Read),
        star: None,
    };
    assert_eq!(
        resolved(&store, &ada, &intent).await,
        Some((
            ProtoOp::SetFlags {
                // In the order of the folders' paths.
                remotes: vec![at_archive.clone(), remote(1), remote(2)],
                read: Some(ReadState::Read),
                star: None,
            },
            vec![messages[0], messages[1]]
        ))
    );
    let destroy = RemoteIntent::Destroy {
        messages: vec![messages[1]],
    };
    assert_eq!(
        resolved(&store, &ada, &destroy).await,
        Some((
            ProtoOp::Destroy {
                remotes: vec![remote(2)]
            },
            vec![messages[1]]
        ))
    );
    // Nothing to ask of a server that holds none of them.
    for none in [vec![messages[2]], Vec::new()] {
        let local = RemoteIntent::SetMailbox {
            messages: none,
            role: mail_domain::MailboxRole::Archive,
        };
        assert_eq!(resolved(&store, &ada, &local).await, None);
    }
}

#[tokio::test]
async fn a_message_waiting_to_be_found_is_the_servers_though_it_has_no_address() {
    let (_dir, store, ada, messages) = resolving().await;
    committed!(store, w => crate::remote::unmap(&mut w, &ada, &remote(2), Some("Archive")).await.unwrap());
    let intent = RemoteIntent::SetFlags {
        messages: vec![messages[1], messages[2]],
        read: None,
        star: Some(Star::Starred),
    };
    assert_eq!(
        resolved(&store, &ada, &intent).await,
        Some((
            ProtoOp::SetFlags {
                remotes: Vec::new(),
                read: None,
                star: Some(Star::Starred),
            },
            vec![messages[1]]
        ))
    );
}

#[tokio::test]
async fn a_label_is_the_name_the_server_knows_it_by_and_a_filing_into_none_is_nothing() {
    let (_dir, store, ada, messages) = resolving().await;
    let bob = id("bob");
    fixture::add(&store, &bob, "bob@example.test").await;
    let (travel, work) = (
        fixture::label(&store, &ada, "Travel").await,
        fixture::label(&store, &ada, "Work").await,
    );
    let theirs = fixture::label(&store, &bob, "Theirs").await;

    let set = RemoteIntent::SetLabels {
        messages: vec![messages[1]],
        // A label of another account, or none, has no name here.
        add: vec![travel, theirs],
        remove: vec![work, LabelId::generate()],
    };
    assert_eq!(
        resolved(&store, &ada, &set).await,
        Some((
            ProtoOp::SetLabels {
                remotes: vec![remote(2)],
                add: vec!["Travel".to_owned()],
                remove: vec!["Work".to_owned()],
            },
            vec![messages[1]]
        ))
    );
    for (intent, op) in [
        (
            RemoteIntent::File {
                messages: vec![messages[1]],
                label: travel,
            },
            ProtoOp::File {
                remotes: vec![remote(2)],
                folder: "Travel".to_owned(),
            },
        ),
        (
            RemoteIntent::Copy {
                messages: vec![messages[1]],
                label: work,
            },
            ProtoOp::Copy {
                remotes: vec![remote(2)],
                folder: "Work".to_owned(),
            },
        ),
    ] {
        assert_eq!(
            resolved(&store, &ada, &intent).await,
            Some((op, vec![messages[1]]))
        );
    }
    // A label deleted since the intent was made leaves nothing to file into.
    committed!(store, w => crate::label::remove(&mut w, travel).await.unwrap());
    let filing = RemoteIntent::File {
        messages: vec![messages[1]],
        label: travel,
    };
    assert_eq!(resolved(&store, &ada, &filing).await, None);
}

#[tokio::test]
async fn an_intent_that_names_no_held_message_is_its_own_operation() {
    let (_dir, store, ada, _messages) = resolving().await;
    let intent = RemoteIntent::KeepDraft {
        draft: DraftId::generate(),
        mailbox: MailboxRef {
            account: ada.clone(),
            path: "Drafts".to_owned(),
        },
        message_id: "d@example.test".to_owned(),
    };
    let expected = mail_logic::dispatch::unaddressed(&intent).unwrap();
    assert_eq!(
        resolved(&store, &ada, &intent).await,
        Some((expected, Vec::new()))
    );
}

/// Queues the upload of `bytes` into `Sent`, at `now`.
async fn enqueue_upload(store: &Store, ada: &AccountId, bytes: &[u8], now: i64) -> OutboxId {
    let mailbox = MailboxRef {
        account: ada.clone(),
        path: "Sent".to_owned(),
    };
    committed!(store, w => {
        let raw = crate::blob::put(&mut w, bytes).await.unwrap();
        let op = ProtoOp::Append {
            mailbox: mailbox.clone(),
            flags: Vec::new(),
            date: None,
            raw,
        };
        let intent = RemoteIntent::Append {
            mailbox: mailbox.clone(),
            flags: Vec::new(),
            date: None,
            raw,
        };
        let queued = Queued {
            account: ada,
            op: &op,
            intent: &intent,
            raw: Some(raw),
            messages: &[],
            undo: &patch(Vec::new()),
            undo_blobs: &[],
            forward: None,
            now: at(now),
        };
        enqueue(&mut w, &queued).await.unwrap()
    })
    .0
}

#[tokio::test]
async fn a_refused_upload_of_a_sent_copy_is_said_as_that_with_its_subject() {
    let (_dir, store, ada, _identity) = setup().await;
    let bytes = b"From: ada@example.test\r\nSubject: Lunch\r\n\r\nYes\r\n";
    let copy = enqueue_upload(&store, &ada, bytes, 1_000).await;
    committed!(store, w => set_sent_copy(&mut w, copy).await.unwrap());
    let other = enqueue_upload(&store, &ada, b"Subject: Imported\r\n\r\nx\r\n", 1_000).await;
    let refused = || Settle::Failed {
        reason: "no such mailbox".to_owned(),
        retry: Retry::Fatal,
    };
    settle_as(&store, copy, refused(), 2_000).await;
    settle_as(&store, other, refused(), 3_000).await;
    let mut read = store.read().await.unwrap();
    let kept = crate::not_done::list(&mut read).await.unwrap();
    let said: Vec<_> = kept
        .iter()
        .map(|one| (one.kind.clone(), one.subject.as_deref()))
        .collect();
    assert_eq!(
        said,
        [(Missed::Change, None), (Missed::SentCopy, Some("Lunch"))]
    );
}

#[tokio::test]
async fn a_refused_sent_copy_that_cannot_be_read_is_given_up_and_not_said_to_be_kept() {
    let (_dir, store, ada, _identity) = setup().await;
    let bytes = b"Subject: Lunch\r\n\r\nYes\r\n";
    let copy = enqueue_upload(&store, &ada, bytes, 1_000).await;
    committed!(store, w => set_sent_copy(&mut w, copy).await.unwrap());
    fixture::damage_blob(&store, &BlobHash::of(bytes)).await;
    let refused = Settle::Failed {
        reason: "cannot be read".to_owned(),
        retry: Retry::Fatal,
    };
    settle_as(&store, copy, refused, 2_000).await;
    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, copy).await.unwrap(), None);
    let kept = crate::not_done::list(&mut read).await.unwrap();
    assert!(
        matches!(kept.as_slice(), [one] if one.kind == Missed::Change),
        "{kept:?}"
    );
}

#[tokio::test]
async fn messages_that_could_not_be_read_are_one_row_for_each_folder_until_put_away() {
    let (_dir, store, ada, _identity) = setup().await;
    committed!(store, w => {
        crate::not_done::keep_unreadable(&mut w, &ada, "INBOX", 1, at(1_000)).await.unwrap();
        crate::not_done::keep_unreadable(&mut w, &ada, "Old", 3, at(2_000)).await.unwrap();
        crate::not_done::keep_unreadable(&mut w, &ada, "INBOX", 1, at(3_000)).await.unwrap();
        crate::not_done::keep_unreadable(&mut w, &ada, "INBOX", 0, at(4_000)).await.unwrap();
    });
    let kept = async || {
        let mut read = store.read().await.unwrap();
        crate::not_done::list(&mut read).await.unwrap()
    };
    let rows = kept().await;
    let folder = |folder: &str, count| Missed::Unreadable {
        folder: folder.to_owned(),
        count,
    };
    assert_eq!(
        rows.iter().map(|one| one.kind.clone()).collect::<Vec<_>>(),
        [folder("INBOX", 2), folder("Old", 3)]
    );
    committed!(store, w => crate::not_done::remove(&mut w, rows[0].id).await.unwrap());
    assert_eq!(kept().await.len(), 1);
}
