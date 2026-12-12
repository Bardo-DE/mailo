use mail_domain::commit::Written;
use mail_domain::{
    AccountId, Change, ChangeId, Commit, DraftId, Expect, IsDefault, Judged, MessageId, Patch,
    ProtoOp, Queue, ReadState, RemoteIntent, RemoteRef, Resolve, Row, SendState, ThreadId,
    Unplaced,
};
use mail_store::testing::{self, Table, at, id};
use mail_store::{Store, draft, junk, message, remote};

use super::{CommitError, commit};

struct Seed {
    _dir: tempfile::TempDir,
    store: Store,
    ada: AccountId,
    /// The first is on the server at `INBOX` uid 1; the second is local. Both unread.
    messages: [MessageId; 2],
    draft: DraftId,
}

fn remote_at(uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid,
    }
}

async fn seed() -> Seed {
    let (dir, store) = testing::open().await;
    let ada = id("ada");
    testing::add(&store, &ada, "ada@example.test").await;
    testing::folders(&store, &ada, &["INBOX"]).await;
    let identity =
        testing::add_identity(&store, &ada, "ada@example.test", IsDefault::Default).await;
    let thread = ThreadId::generate();
    let records = [
        testing::record(&ada, thread, 1),
        testing::record(&ada, thread, 2),
    ];
    testing::put(&store, &records).await;
    let held = testing::draft(&ada, identity, "hello", 100);
    let mut write = store.write().await.unwrap();
    remote::put(&mut write, &ada, &remote_at(1), records[0].id)
        .await
        .unwrap();
    draft::put(&mut write, &held).await.unwrap();
    write.commit().await.unwrap();
    Seed {
        _dir: dir,
        store,
        ada,
        messages: [records[0].id, records[1].id],
        draft: held.id,
    }
}

fn patch(changes: Vec<Change>) -> Patch {
    Patch {
        id: ChangeId::generate(),
        changes,
    }
}

fn mark_read(messages: &[MessageId]) -> RemoteIntent {
    RemoteIntent::SetFlags {
        messages: messages.to_vec(),
        read: Some(ReadState::Read),
        star: None,
    }
}

/// A commit of marking `message` read, with the queue and rows given.
fn reading(seed: &Seed, message: MessageId, queue: Vec<Queue>, rows: Vec<Row>) -> Commit {
    Commit {
        account: seed.ada.clone(),
        at: at(5_000),
        forward: patch(vec![Change::MessageRead(message, ReadState::Read)]),
        queue,
        rows,
    }
}

fn queue_read(message: MessageId, resolve: Resolve, unplaced: Unplaced) -> Queue {
    Queue {
        intent: mark_read(&[message]),
        undo: patch(vec![Change::MessageRead(message, ReadState::Unread)]),
        id: None,
        resolve,
        unplaced,
    }
}

/// Writes `commit` in a transaction of its own and commits it, if it is written.
async fn run(seed: &Seed, commit_of: &Commit) -> Result<Written, CommitError> {
    let mut write = seed.store.write().await.unwrap();
    let written = commit(&mut write, commit_of).await?;
    write.commit().await.unwrap();
    Ok(written)
}

async fn read_of(seed: &Seed, id: MessageId) -> ReadState {
    let mut read = seed.store.read().await.unwrap();
    message::get(&mut read, id)
        .await
        .unwrap()
        .unwrap()
        .record
        .read
}

async fn state_of(seed: &Seed) -> SendState {
    let mut read = seed.store.read().await.unwrap();
    draft::get(&mut read, seed.draft)
        .await
        .unwrap()
        .unwrap()
        .state
}

async fn reminder(seed: &Seed) -> Option<draft::Held> {
    let mut read = seed.store.read().await.unwrap();
    draft::held_for(&mut read, seed.draft).await.unwrap()
}

/// The messages the account's filter has learned as spam and as not spam.
async fn junk_totals(seed: &Seed, words: &[String]) -> (u64, u64) {
    let mut read = seed.store.read().await.unwrap();
    let counts = junk::counts(&mut read, &seed.ada, words).await.unwrap();
    (counts.spam, counts.ham)
}

#[tokio::test]
async fn a_commit_writes_the_patch_the_queued_work_and_the_rows_together() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let wanted = reading(
        &seed,
        held,
        vec![queue_read(held, Resolve::AfterForward, Unplaced::Skip)],
        vec![Row::SendState {
            draft: seed.draft,
            state: SendState::Queued,
            at: at(5_000),
        }],
    );
    let written = run(&seed, &wanted).await.unwrap();
    assert_eq!(written.queued.len(), 1);
    assert!(written.queued[0].is_some());
    assert!(!written.keys_changed);
    assert_eq!(read_of(&seed, held).await, ReadState::Read);
    assert_eq!(state_of(&seed).await, SendState::Queued);
    assert_eq!(
        testing::outbox_ops(&seed.store, &seed.ada).await,
        vec![ProtoOp::SetFlags {
            remotes: vec![remote_at(1)],
            read: Some(ReadState::Read),
            star: None,
        }]
    );
}

#[tokio::test]
async fn work_that_names_nothing_the_server_holds_is_skipped_or_refuses_the_commit() {
    let seed = seed().await;
    let [_, local] = seed.messages;
    let skipped = reading(
        &seed,
        local,
        vec![queue_read(local, Resolve::AfterForward, Unplaced::Skip)],
        Vec::new(),
    );
    assert_eq!(run(&seed, &skipped).await.unwrap().queued, vec![None]);
    assert_eq!(read_of(&seed, local).await, ReadState::Read);

    let [held, _] = seed.messages;
    let refused = Commit {
        forward: patch(vec![Change::MessageRead(held, ReadState::Read)]),
        queue: vec![queue_read(local, Resolve::AfterForward, Unplaced::Rollback)],
        ..skipped
    };
    let mut write = seed.store.write().await.unwrap();
    let error = commit(&mut write, &refused).await.unwrap_err();
    assert!(matches!(error, CommitError::NotQueued));
    // The caller drops the transaction: the patch it had written goes with it.
    drop(write);
    assert_eq!(read_of(&seed, held).await, ReadState::Unread);
    assert_eq!(testing::count(&seed.store, Table::Outbox).await, 0);
}

#[tokio::test]
async fn a_draft_changed_since_it_was_read_refuses_the_commit_and_nothing_is_written() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let expecting = |updated, state| {
        Row::Expect(Expect::Draft {
            draft: seed.draft,
            updated,
            state,
        })
    };
    for stale in [
        expecting(at(101), SendState::Editing),
        expecting(at(100), SendState::Queued),
    ] {
        let wanted = reading(
            &seed,
            held,
            vec![queue_read(held, Resolve::AfterForward, Unplaced::Skip)],
            vec![stale],
        );
        let mut write = seed.store.write().await.unwrap();
        assert!(matches!(
            commit(&mut write, &wanted).await,
            Err(CommitError::Stale)
        ));
        // Checked before anything is written: the transaction holds nothing even undropped.
        let held_now = message::get(&mut write, held).await.unwrap().unwrap();
        assert_eq!(held_now.record.read, ReadState::Unread);
        drop(write);
    }
    assert_eq!(read_of(&seed, held).await, ReadState::Unread);
    assert_eq!(testing::count(&seed.store, Table::Outbox).await, 0);
}

#[tokio::test]
async fn a_draft_gone_since_it_was_read_is_stale() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let wanted = reading(
        &seed,
        held,
        Vec::new(),
        vec![Row::Expect(Expect::Draft {
            draft: DraftId::generate(),
            updated: at(100),
            state: SendState::Editing,
        })],
    );
    assert!(matches!(run(&seed, &wanted).await, Err(CommitError::Stale)));
}

#[tokio::test]
async fn a_draft_as_it_was_read_lets_the_commit_through() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let wanted = reading(
        &seed,
        held,
        Vec::new(),
        vec![
            Row::Expect(Expect::Draft {
                draft: seed.draft,
                updated: at(100),
                state: SendState::Editing,
            }),
            Row::SendState {
                draft: seed.draft,
                state: SendState::Queued,
                at: at(5_000),
            },
        ],
    );
    run(&seed, &wanted).await.unwrap();
    assert_eq!(state_of(&seed).await, SendState::Queued);
}

#[tokio::test]
async fn a_commit_the_caller_drops_is_rolled_back_as_a_whole() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let wanted = reading(
        &seed,
        held,
        vec![queue_read(held, Resolve::AfterForward, Unplaced::Skip)],
        vec![Row::SendState {
            draft: seed.draft,
            state: SendState::Queued,
            at: at(5_000),
        }],
    );
    let mut write = seed.store.write().await.unwrap();
    commit(&mut write, &wanted).await.unwrap();
    drop(write);
    assert_eq!(read_of(&seed, held).await, ReadState::Unread);
    assert_eq!(state_of(&seed).await, SendState::Editing);
    assert_eq!(testing::count(&seed.store, Table::Outbox).await, 0);
}

#[tokio::test]
async fn a_deletion_is_addressed_before_the_patch_takes_the_addresses_with_the_message() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let wanted = Commit {
        account: seed.ada.clone(),
        at: at(5_000),
        forward: patch(vec![Change::MessageDelete(held)]),
        queue: vec![Queue {
            intent: RemoteIntent::Destroy {
                messages: vec![held],
            },
            undo: patch(Vec::new()),
            id: None,
            resolve: Resolve::BeforeForward,
            unplaced: Unplaced::Skip,
        }],
        rows: Vec::new(),
    };
    let written = run(&seed, &wanted).await.unwrap();
    assert!(written.queued[0].is_some());
    let mut read = seed.store.read().await.unwrap();
    assert!(message::get(&mut read, held).await.unwrap().is_none());
    drop(read);
    assert_eq!(
        testing::outbox_ops(&seed.store, &seed.ada).await,
        vec![ProtoOp::Destroy {
            remotes: vec![remote_at(1)]
        }]
    );
}

#[tokio::test]
async fn work_not_yet_tried_is_withdrawn_and_its_undo_put_back() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let act = reading(
        &seed,
        held,
        vec![Queue {
            id: Some(ChangeId::generate()),
            ..queue_read(held, Resolve::AfterForward, Unplaced::Skip)
        }],
        Vec::new(),
    );
    let forward = act.queue[0].id.unwrap();
    let inverse = act.queue[0].undo.clone();
    run(&seed, &act).await.unwrap();
    assert_eq!(read_of(&seed, held).await, ReadState::Read);

    let take_back = Commit {
        account: seed.ada.clone(),
        at: at(6_000),
        forward: patch(Vec::new()),
        queue: Vec::new(),
        rows: vec![Row::Withdrawn { forward, inverse }],
    };
    run(&seed, &take_back).await.unwrap();
    assert_eq!(read_of(&seed, held).await, ReadState::Unread);
    assert_eq!(testing::count(&seed.store, Table::Outbox).await, 0);
}

#[tokio::test]
async fn a_composers_reminder_is_held_and_released() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let hold = reading(
        &seed,
        held,
        Vec::new(),
        vec![Row::FollowUpHeld {
            draft: seed.draft,
            account: seed.ada.clone(),
            message_id: testing::rfc("reminder@example.test"),
            thread: None,
            due: at(9_000),
            set: at(5_000),
        }],
    );
    run(&seed, &hold).await.unwrap();
    assert_eq!(reminder(&seed).await.map(|held| held.at), Some(at(9_000)));

    let release = reading(
        &seed,
        held,
        Vec::new(),
        vec![Row::FollowUpReleased { draft: seed.draft }],
    );
    run(&seed, &release).await.unwrap();
    assert_eq!(reminder(&seed).await, None);
}

#[tokio::test]
async fn the_junk_filter_learns_a_message_and_forgets_it() {
    let seed = seed().await;
    let [held, _] = seed.messages;
    let words = vec!["prize".to_owned()];
    let teach = reading(
        &seed,
        held,
        Vec::new(),
        vec![Row::JunkTaught {
            account: seed.ada.clone(),
            message: held,
            words: words.clone(),
            judged: Judged::Spam,
        }],
    );
    run(&seed, &teach).await.unwrap();
    assert_eq!(junk_totals(&seed, &words).await, (1, 0));

    let forget = reading(
        &seed,
        held,
        Vec::new(),
        vec![Row::JunkForgotten {
            account: seed.ada.clone(),
            message: held,
            judged: Judged::Spam,
        }],
    );
    run(&seed, &forget).await.unwrap();
    assert_eq!(junk_totals(&seed, &words).await, (0, 0));
}
