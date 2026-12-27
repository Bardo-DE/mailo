use mail_domain::{
    AccountId, Body, Change, ChangeId, Fetched, Hue, Ingest, Keyword, Label, LabelOrigin,
    MailboxRef, MailboxRole, Membership, Message, MessageId, Patch, ProtoOp, ReadState,
    RemoteIntent, RemoteRef, ReplyMark, Row, ServerLabels, Sighting, Star, SyncCursor, Taught,
    UidValidity,
};
use mail_store::message::Stored;
use mail_store::testing as seed;
use mail_store::{Store, blob, contact, label, message, outbox, remote, sync};
use tempfile::TempDir;

use super::*;

/// A store with an account `ada` and the folders `INBOX`, `Archive` and `Trash`.
async fn ada() -> (TempDir, Store, AccountId) {
    let (dir, store) = seed::open().await;
    let ada = seed::id("ada");
    seed::add(&store, &ada, "ada@example.test").await;
    seed::folders(&store, &ada, &["INBOX", "Archive", "Trash"]).await;
    (dir, store, ada)
}

fn imap(path: &str, uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: path.to_owned(),
        uidvalidity: 7,
        uid,
    }
}

/// An ingest of `path` that says nothing.
fn nothing(ada: &AccountId, path: &str) -> Ingest {
    Ingest {
        mailbox: MailboxRef {
            account: ada.clone(),
            path: path.to_owned(),
        },
        validity: UidValidity::Same,
        cursor: None,
        messages: Vec::new(),
        flags: Vec::new(),
        labels: Vec::new(),
        label_names: Vec::new(),
        flag_colors: Vec::new(),
        reply_marks: Vec::new(),
        provider_threads: Vec::new(),
        gone: Vec::new(),
    }
}

/// Message `n` of `ada` as a server gives it at `remote`, with its bytes stored.
async fn arrival(store: &Store, ada: &AccountId, n: u128, remote: RemoteRef) -> Fetched {
    let mut write = store.write().await.unwrap();
    let raw = blob::put(
        &mut write,
        format!("From: sender@example.test\r\n\r\nbody {n}").as_bytes(),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    let message = Message {
        account: ada.clone(),
        body: Body::Present {
            text: Some(format!("body {n}")),
            raw,
        },
        ..mail_domain::testing::message(n, "sender@example.test", &format!("Subject {n}"), "")
    };
    Fetched {
        remote,
        key: message.key.clone(),
        raw,
        message,
    }
}

/// The same message with only its headers.
fn headers_only(fetched: &Fetched) -> Fetched {
    let mut held = fetched.clone();
    held.message.body = Body::Absent;
    held
}

async fn run(store: &Store, ada: &AccountId, ingest: Ingest) -> Ingested {
    super::ingest(store, ada, ingest, &[], seed::at(10_000))
        .await
        .unwrap()
}

/// `count` messages in the inbox, message `n` at uid `n`, each in a thread of its own.
async fn delivered(store: &Store, ada: &AccountId, count: u128) -> Vec<Fetched> {
    let mut all = Vec::new();
    for n in 1..=count {
        all.push(arrival(store, ada, n, imap("INBOX", u32::try_from(n).unwrap())).await);
    }
    let mut first = nothing(ada, "INBOX");
    first.messages = all.clone();
    run(store, ada, first).await;
    all
}

async fn stored(store: &Store, id: MessageId) -> Stored {
    let mut read = store.read().await.unwrap();
    message::get(&mut read, id).await.unwrap().unwrap()
}

async fn at_remote(store: &Store, ada: &AccountId, at: &RemoteRef) -> Option<MessageId> {
    let mut read = store.read().await.unwrap();
    remote::message_of(&mut read, ada, at).await.unwrap()
}

fn sorted(mut labels: Vec<mail_domain::LabelId>) -> Vec<mail_domain::LabelId> {
    labels.sort_by_key(ToString::to_string);
    labels
}

fn upserts(patch: &Patch) -> usize {
    patch
        .changes
        .iter()
        .filter(|change| matches!(change, Change::MessageUpsert(_)))
        .count()
}

/// An ingest of `INBOX` that says every message of `1..=count` is unread and unstarred, except
/// those of `read`, which are read.
fn flags_of(ada: &AccountId, count: u32, read: &[u32]) -> Ingest {
    Ingest {
        flags: (1..=count)
            .map(|uid| {
                let state = if read.contains(&uid) {
                    ReadState::Read
                } else {
                    ReadState::Unread
                };
                (imap("INBOX", uid), state, Star::Unstarred)
            })
            .collect(),
        ..nothing(ada, "INBOX")
    }
}

#[tokio::test]
async fn a_fresh_message_is_stored_with_a_thread_and_an_address() {
    let (_dir, store, ada) = ada().await;
    let fetched = arrival(&store, &ada, 1, imap("INBOX", 1)).await;
    let mut ingest = nothing(&ada, "INBOX");
    ingest.messages = vec![fetched.clone()];

    let done = run(&store, &ada, ingest).await;

    assert_eq!(
        done.patch.changes,
        [Change::MessageUpsert(Box::new(fetched.message.clone()))]
    );
    assert_eq!(
        at_remote(&store, &ada, &fetched.remote).await,
        Some(fetched.message.id)
    );
    let mut read = store.read().await.unwrap();
    assert!(
        mail_store::thread::exists(&mut read, fetched.message.thread)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn one_message_in_two_mailboxes_is_one_message_with_two_addresses() {
    let (_dir, store, ada) = ada().await;
    let inbox = arrival(&store, &ada, 1, imap("INBOX", 1)).await;
    let mut all = inbox.clone();
    all.remote = imap("Archive", 9);
    // The second copy is a new message as far as ids go; its key says it is the first.
    all.message.id = MessageId::generate();
    let mut ingest = nothing(&ada, "INBOX");
    ingest.messages = vec![inbox.clone(), all.clone()];

    let done = run(&store, &ada, ingest).await;

    assert_eq!(upserts(&done.patch), 1);
    assert_eq!(seed::message_ids(&store, &ada).await, [inbox.message.id]);
    assert_eq!(
        at_remote(&store, &ada, &all.remote).await,
        Some(inbox.message.id)
    );
    assert_eq!(
        at_remote(&store, &ada, &inbox.remote).await,
        Some(inbox.message.id)
    );
}

#[tokio::test]
async fn the_same_message_arriving_again_is_not_written_again() {
    let (_dir, store, ada) = ada().await;
    let fetched = arrival(&store, &ada, 1, imap("INBOX", 1)).await;
    let mut ingest = nothing(&ada, "INBOX");
    ingest.messages = vec![fetched];
    run(&store, &ada, ingest.clone()).await;

    let again = run(&store, &ada, ingest).await;

    assert!(again.patch.changes.is_empty());
    assert_eq!(seed::message_ids(&store, &ada).await.len(), 1);
}

#[tokio::test]
async fn a_message_held_by_its_headers_gets_its_body_and_keeps_its_flags() {
    let (_dir, store, ada) = ada().await;
    let whole = arrival(&store, &ada, 1, imap("INBOX", 1)).await;
    let mut headers = nothing(&ada, "INBOX");
    headers.messages = vec![headers_only(&whole)];
    run(&store, &ada, headers).await;
    run(&store, &ada, flags_of(&ada, 1, &[1])).await;

    let mut body = nothing(&ada, "INBOX");
    body.messages = vec![whole.clone()];
    let done = run(&store, &ada, body).await;

    assert_eq!(upserts(&done.patch), 1);
    let held = stored(&store, whole.message.id).await;
    assert_eq!(held.record.body.raw(), Some(whole.raw));
    assert_eq!(held.record.body.text(), Some("body 1"));
    // The body arriving says nothing about whether the person has read it.
    assert_eq!(held.record.read, ReadState::Read);
}

#[tokio::test]
async fn whether_a_message_came_through_a_list_is_kept_from_its_headers_then_its_body() {
    let (_dir, store, ada) = ada().await;
    let whole = arrival(&store, &ada, 1, imap("INBOX", 1)).await;
    let mut write = store.write().await.unwrap();
    // A server's description of the message, which did not say its headers.
    let partial = blob::put(&mut write, b"X-Mailo-Partial-Headers: yes\r\n\r\n")
        .await
        .unwrap();
    let listed = blob::put(&mut write, b"List-Id: <l.example.test>\r\n\r\nbody")
        .await
        .unwrap();
    write.commit().await.unwrap();
    let via = async || {
        let mut read = store.read().await.unwrap();
        message::via_of(&mut read, whole.message.id).await.unwrap()
    };

    let mut headers = nothing(&ada, "INBOX");
    headers.messages = vec![headers_only(&whole)];
    headers.messages[0].raw = partial;
    run(&store, &ada, headers).await;
    assert_eq!(via().await, mail_domain::Via::Unknown);

    let mut body = nothing(&ada, "INBOX");
    let mut arrived = whole.clone();
    arrived.raw = listed;
    body.messages = vec![arrived];
    run(&store, &ada, body).await;
    assert_eq!(via().await, mail_domain::Via::List);

    // Another copy with no list header takes nothing away.
    let mut again = nothing(&ada, "INBOX");
    again.messages = vec![headers_only(&whole)];
    run(&store, &ada, again).await;
    assert_eq!(via().await, mail_domain::Via::List);
}

#[tokio::test]
async fn a_message_found_in_a_folder_and_then_in_the_inbox_moves_to_the_inbox() {
    let (_dir, store, ada) = ada().await;
    let mut filed = arrival(&store, &ada, 1, imap("Archive", 1)).await;
    filed.message.mailbox = MailboxRole::Archive;
    let mut first = nothing(&ada, "Archive");
    first.messages = vec![filed.clone()];
    run(&store, &ada, first).await;
    assert_eq!(
        stored(&store, filed.message.id).await.record.role,
        MailboxRole::Archive
    );

    let mut copy = filed.clone();
    copy.remote = imap("INBOX", 4);
    copy.message.mailbox = MailboxRole::Inbox;
    let mut second = nothing(&ada, "INBOX");
    second.messages = vec![copy];
    let done = run(&store, &ada, second).await;

    assert_eq!(
        done.patch.changes,
        [Change::MessageMailbox(filed.message.id, MailboxRole::Inbox)]
    );
    assert_eq!(
        stored(&store, filed.message.id).await.record.role,
        MailboxRole::Inbox
    );
}

#[tokio::test]
async fn flags_the_store_already_holds_are_not_written_again() {
    let (_dir, store, ada) = ada().await;
    delivered(&store, &ada, 5).await;

    let first = run(&store, &ada, flags_of(&ada, 5, &[2])).await;
    let mut commits = store.subscribe();
    let second = run(&store, &ada, flags_of(&ada, 5, &[2])).await;

    // The first says the one message that was read; the second has nothing to say.
    assert_eq!(first.patch.changes.len(), 1);
    assert!(second.patch.changes.is_empty());
    assert!(
        commits.try_recv().is_err(),
        "a sync that finds nothing new says nothing"
    );
}

#[tokio::test]
async fn one_flag_flipped_among_many_changes_that_message_and_its_conversation_only() {
    let (_dir, store, ada) = ada().await;
    let all = delivered(&store, &ada, 6).await;
    run(&store, &ada, flags_of(&ada, 6, &[])).await;

    let done = run(&store, &ada, flags_of(&ada, 6, &[4])).await;

    assert_eq!(
        done.patch.changes,
        [Change::MessageRead(all[3].message.id, ReadState::Read)]
    );
    let mut reads = Vec::new();
    for fetched in &all {
        reads.push(stored(&store, fetched.message.id).await.record.read);
    }
    let expected: Vec<ReadState> = (1..=6)
        .map(|n| {
            if n == 4 {
                ReadState::Read
            } else {
                ReadState::Unread
            }
        })
        .collect();
    assert_eq!(reads, expected);
}

#[tokio::test]
async fn a_star_and_its_colour_are_written_where_they_differ() {
    let (_dir, store, ada) = ada().await;
    let all = delivered(&store, &ada, 2).await;
    let mut said = nothing(&ada, "INBOX");
    said.flags = vec![(imap("INBOX", 1), ReadState::Unread, Star::Starred)];
    said.flag_colors = vec![(imap("INBOX", 1), Hue::Blue), (imap("INBOX", 2), Hue::Red)];

    let done = run(&store, &ada, said).await;

    let id = all[0].message.id;
    assert_eq!(
        done.patch.changes,
        [
            Change::MessageStar(id, Star::Starred),
            Change::MessageFlag(id, Hue::Blue)
        ]
    );
    let held = stored(&store, id).await;
    assert_eq!(
        (held.record.star, held.record.flag),
        (Star::Starred, Hue::Blue)
    );
}

#[tokio::test]
async fn the_labels_a_server_lists_are_the_labels_a_message_has() {
    let (_dir, store, ada) = ada().await;
    let all = delivered(&store, &ada, 1).await;
    let id = all[0].message.id;
    let mut listed = nothing(&ada, "INBOX");
    listed.label_names = vec![(
        imap("INBOX", 1),
        vec!["Receipts".to_owned(), "Travel".to_owned()],
    )];

    let first = run(&store, &ada, listed).await;

    assert_eq!(first.patch.changes.len(), 2);
    let mut read = store.read().await.unwrap();
    let receipts = label::by_name(&mut read, &ada, "Receipts")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipts.origin, LabelOrigin::Provider);
    let travel = label::by_name(&mut read, &ada, "Travel")
        .await
        .unwrap()
        .unwrap();
    drop(read);
    assert_eq!(
        sorted(stored(&store, id).await.record.labels),
        sorted(vec![receipts.id, travel.id])
    );

    // The list is complete: Travel is gone from the server, and Work is new.
    let mut next = nothing(&ada, "INBOX");
    next.label_names = vec![(
        imap("INBOX", 1),
        vec!["Receipts".to_owned(), "Work".to_owned()],
    )];
    let second = run(&store, &ada, next).await;

    let mut read = store.read().await.unwrap();
    let work = label::by_name(&mut read, &ada, "Work")
        .await
        .unwrap()
        .unwrap();
    drop(read);
    assert_eq!(
        second.patch.changes,
        [
            Change::MessageLabel(id, work.id, Membership::In),
            Change::MessageLabel(id, travel.id, Membership::Out),
        ]
    );
    assert_eq!(
        sorted(stored(&store, id).await.record.labels),
        sorted(vec![receipts.id, work.id])
    );
}

#[tokio::test]
async fn as_keywords_a_name_finds_its_label_by_keyword_and_a_local_label_is_left_alone() {
    let (_dir, store, ada) = ada().await;
    let mut caps = seed::caps();
    caps.labels = ServerLabels::Keywords;
    let mut write = store.write().await.unwrap();
    mail_store::account::put_caps(&mut write, &ada, &caps)
        .await
        .unwrap();
    // The person keeps their labels on the server, which is what makes keywords of them.
    mail_store::account::set_keep_labels(&mut write, &ada, true)
        .await
        .unwrap();
    write.commit().await.unwrap();
    let project = seed::label(&store, &ada, "Project X").await;
    let local = seed::label(&store, &ada, "!!!").await;
    let all = delivered(&store, &ada, 1).await;
    let id = all[0].message.id;
    let mut write = store.write().await.unwrap();
    message::change_labels(
        &mut write,
        &[(id, local, Membership::In), (id, project, Membership::In)],
    )
    .await
    .unwrap();
    write.commit().await.unwrap();

    // The server lists the keyword the label is written as, and nothing for the local one.
    let mut listed = nothing(&ada, "INBOX");
    listed.label_names = vec![(imap("INBOX", 1), vec!["Project_X".to_owned()])];
    let done = run(&store, &ada, listed).await;

    assert!(done.patch.changes.is_empty(), "{:?}", done.patch.changes);
    let mut read = store.read().await.unwrap();
    assert_eq!(label::list(&mut read, &ada).await.unwrap().len(), 2);
    drop(read);
    assert_eq!(stored(&store, id).await.record.labels.len(), 2);

    // The server no longer lists it: the keyword label goes, the local one stays.
    let mut emptied = nothing(&ada, "INBOX");
    emptied.label_names = vec![(imap("INBOX", 1), Vec::new())];
    run(&store, &ada, emptied).await;
    assert_eq!(stored(&store, id).await.record.labels, [local]);
}

#[tokio::test]
async fn a_label_definition_is_written_and_changed() {
    let (_dir, store, ada) = ada().await;
    let label = Label {
        id: mail_domain::LabelId::generate(),
        account: ada.clone(),
        name: "Receipts".to_owned(),
        color: None,
        origin: LabelOrigin::Provider,
    };
    let mut first = nothing(&ada, "INBOX");
    first.labels = vec![label.clone()];
    run(&store, &ada, first).await;
    let renamed = Label {
        name: "Bills".to_owned(),
        color: Some(Hue::Green),
        ..label.clone()
    };
    let mut second = nothing(&ada, "INBOX");
    second.labels = vec![renamed.clone()];
    run(&store, &ada, second).await;

    let mut read = store.read().await.unwrap();
    assert_eq!(
        label::get(&mut read, label.id).await.unwrap(),
        Some(renamed)
    );
}

#[tokio::test]
async fn the_server_thread_ids_are_kept_against_the_address() {
    let (_dir, store, ada) = ada().await;
    let mut said = nothing(&ada, "INBOX");
    said.provider_threads = vec![(imap("INBOX", 3), "thrid-3".to_owned())];

    run(&store, &ada, said).await;

    let mut read = store.read().await.unwrap();
    assert_eq!(
        remote::thread_id_of(&mut read, &ada, &imap("INBOX", 3))
            .await
            .unwrap(),
        Some("thrid-3".to_owned())
    );
}

/// A message held in the inbox and in the archive.
async fn in_two_mailboxes(store: &Store, ada: &AccountId) -> Fetched {
    let inbox = arrival(store, ada, 1, imap("INBOX", 1)).await;
    let mut archived = inbox.clone();
    archived.remote = imap("Archive", 5);
    let mut first = nothing(ada, "INBOX");
    first.messages = vec![inbox.clone(), archived];
    run(store, ada, first).await;
    inbox
}

#[tokio::test]
async fn an_expunge_drops_the_address_and_only_then_the_message() {
    let (_dir, store, ada) = ada().await;
    let inbox = in_two_mailboxes(&store, &ada).await;
    let id = inbox.message.id;

    // Gone from the archive, still in the inbox: the message stays, where it is.
    let mut one = nothing(&ada, "Archive");
    one.gone = vec![imap("Archive", 5)];
    let done = run(&store, &ada, one).await;
    assert!(done.patch.changes.is_empty());
    assert_eq!(at_remote(&store, &ada, &imap("Archive", 5)).await, None);
    assert_eq!(stored(&store, id).await.record.role, MailboxRole::Inbox);

    // Gone from the last mailbox: the message is gone.
    let mut last = nothing(&ada, "INBOX");
    last.gone = vec![imap("INBOX", 1)];
    let done = run(&store, &ada, last).await;
    assert_eq!(done.patch.changes, [Change::MessageDelete(id)]);
    assert!(seed::message_ids(&store, &ada).await.is_empty());
}

#[tokio::test]
async fn a_message_another_client_moved_out_of_the_inbox_is_filed_where_it_went() {
    let (_dir, store, ada) = ada().await;
    let inbox = in_two_mailboxes(&store, &ada).await;
    let id = inbox.message.id;

    let mut moved = nothing(&ada, "INBOX");
    moved.gone = vec![imap("INBOX", 1)];
    let done = run(&store, &ada, moved).await;

    assert_eq!(
        done.patch.changes,
        [Change::MessageMailbox(id, MailboxRole::Archive)]
    );
    assert_eq!(stored(&store, id).await.record.role, MailboxRole::Archive);
}

#[tokio::test]
async fn a_uidvalidity_reset_invalidates_the_mailbox_addresses_and_keeps_the_messages() {
    let (_dir, store, ada) = ada().await;
    let all = delivered(&store, &ada, 3).await;
    let mut reset = nothing(&ada, "INBOX");
    reset.validity = UidValidity::Reset;

    run(&store, &ada, reset).await;

    for fetched in &all {
        assert_eq!(at_remote(&store, &ada, &fetched.remote).await, None);
    }
    assert_eq!(seed::message_ids(&store, &ada).await.len(), 3);
}

#[tokio::test]
async fn a_cursor_is_written_only_when_the_ingest_knows_where_the_mailbox_got_to() {
    let (_dir, store, ada) = ada().await;
    let mailbox = nothing(&ada, "INBOX").mailbox;
    run(&store, &ada, nothing(&ada, "INBOX")).await;
    let mut read = store.read().await.unwrap();
    assert_eq!(sync::cursor(&mut read, &mailbox).await.unwrap(), None);
    drop(read);

    let cursor = SyncCursor::Imap {
        uidvalidity: 7,
        uidnext: 100,
        modseq: None,
    };
    let mut surveyed = nothing(&ada, "INBOX");
    surveyed.cursor = Some(cursor.clone());
    run(&store, &ada, surveyed).await;

    let mut read = store.read().await.unwrap();
    assert_eq!(
        sync::cursor(&mut read, &mailbox).await.unwrap(),
        Some(cursor)
    );
}

/// A pass that learns only that a POP mailbox is where it was, at `ms` milliseconds.
async fn pop_pass(store: &Store, ada: &AccountId, ms: i64) {
    let pass = Ingest {
        cursor: Some(SyncCursor::Pop),
        ..nothing(ada, "INBOX")
    };
    super::ingest(store, ada, pass, &[], seed::at(ms))
        .await
        .unwrap();
}

async fn last_synced(store: &Store, ada: &AccountId) -> Option<jiff::Timestamp> {
    let mut read = store.read().await.unwrap();
    sync::last_synced(&mut read, ada).await.unwrap()
}

#[tokio::test]
async fn a_cursor_that_has_not_moved_is_rewritten_only_once_a_minute_by_the_callers_clock() {
    let (_dir, store, ada) = ada().await;
    pop_pass(&store, &ada, 1_000).await;
    assert_eq!(last_synced(&store, &ada).await, Some(seed::at(1_000)));
    // Half a minute on, by the caller's clock: nothing is written.
    pop_pass(&store, &ada, 31_000).await;
    assert_eq!(last_synced(&store, &ada).await, Some(seed::at(1_000)));
    // Past the minute it says the pass ran.
    pop_pass(&store, &ada, 61_001).await;
    assert_eq!(last_synced(&store, &ada).await, Some(seed::at(61_001)));
}

#[tokio::test]
async fn what_the_person_did_that_the_server_has_not_confirmed_goes_back_on_top() {
    let (_dir, store, ada) = ada().await;
    let all = delivered(&store, &ada, 1).await;
    let id = all[0].message.id;
    // The person reads it here, and the entry is queued.
    let mut write = store.write().await.unwrap();
    message::set_read(&mut write, &[id], ReadState::Read)
        .await
        .unwrap();
    outbox::enqueue(
        &mut write,
        &outbox::Queued {
            account: &ada,
            op: &ProtoOp::SetFlags {
                remotes: Vec::new(),
                read: Some(ReadState::Read),
                star: None,
            },
            intent: &RemoteIntent::SetFlags {
                messages: vec![id],
                read: Some(ReadState::Read),
                star: None,
            },
            raw: None,
            messages: &[id],
            undo: &Patch {
                id: ChangeId::generate(),
                changes: Vec::new(),
            },
            undo_blobs: &[],
            forward: None,
            now: seed::at(5),
        },
    )
    .await
    .unwrap();
    write.commit().await.unwrap();

    // The next poll, before the server has the change, says it is still unread.
    let done = run(&store, &ada, flags_of(&ada, 1, &[])).await;

    assert_eq!(
        done.patch.changes,
        [
            Change::MessageRead(id, ReadState::Unread),
            Change::MessageRead(id, ReadState::Read),
        ]
    );
    assert_eq!(stored(&store, id).await.record.read, ReadState::Read);
}

#[tokio::test]
async fn a_reply_mark_the_server_has_not_seen_survives_a_sync() {
    let (_dir, store, ada) = ada().await;
    let all = delivered(&store, &ada, 1).await;
    let id = all[0].message.id;
    let mut write = store.write().await.unwrap();
    message::set_reply_marks(&mut write, &[(id, ReplyMark::Replied, Membership::In)])
        .await
        .unwrap();
    let intent = RemoteIntent::SetKeyword {
        messages: vec![id],
        keyword: Keyword::Answered,
        membership: mail_domain::Membership::In,
    };
    outbox::enqueue(
        &mut write,
        &outbox::Queued {
            account: &ada,
            op: &ProtoOp::SetKeyword {
                remotes: Vec::new(),
                keyword: Keyword::Answered,
                membership: mail_domain::Membership::In,
            },
            intent: &intent,
            raw: None,
            messages: &[id],
            undo: &Patch {
                id: ChangeId::generate(),
                changes: Vec::new(),
            },
            undo_blobs: &[],
            forward: None,
            now: seed::at(5),
        },
    )
    .await
    .unwrap();
    write.commit().await.unwrap();

    let mut unseen = flags_of(&ada, 1, &[]);
    unseen.reply_marks = vec![(imap("INBOX", 1), ReplyMark::Replied, Membership::Out)];
    run(&store, &ada, unseen).await;

    let marks = stored(&store, id).await.record.marks;
    assert!(marks.contains(ReplyMark::Replied), "{marks:?}");
}

#[tokio::test]
async fn the_address_book_learns_from_a_message_once() {
    let (_dir, store, ada) = ada().await;
    let fetched = arrival(&store, &ada, 1, imap("INBOX", 1)).await;
    let mut ingest = nothing(&ada, "INBOX");
    ingest.messages = vec![fetched];
    run(&store, &ada, ingest.clone()).await;
    run(&store, &ada, ingest).await;

    let mut read = store.read().await.unwrap();
    let heard = contact::get(&mut read, "sender@example.test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(heard.received.count, 1);
}

#[tokio::test]
async fn a_row_that_is_not_about_keys_is_refused_and_nothing_of_the_chunk_is_written() {
    let (_dir, store, ada) = ada().await;
    let fetched = arrival(&store, &ada, 1, imap("INBOX", 1)).await;
    let mut ingest = nothing(&ada, "INBOX");
    ingest.messages = vec![fetched];
    let row = Row::FollowUpReleased {
        draft: mail_domain::DraftId::generate(),
    };

    let refused = super::ingest(&store, &ada, ingest, &[row], seed::at(10))
        .await
        .unwrap_err();

    assert_eq!(refused.chunk, 0);
    assert!(refused.written.patch.changes.is_empty());
    assert!(matches!(
        refused.source,
        mail_store::StoreError::Conflict { .. }
    ));
    assert!(seed::message_ids(&store, &ada).await.is_empty());
}

#[tokio::test]
async fn a_batch_of_more_than_a_chunk_is_committed_in_several_writes() {
    let (_dir, store, ada) = ada().await;
    let count = 2 * mail_logic::ingest::CHUNK + 50;
    let mut ingest = nothing(&ada, "INBOX");
    for n in 1..=count {
        ingest.messages.push(
            arrival(
                &store,
                &ada,
                n as u128,
                imap("INBOX", u32::try_from(n).unwrap()),
            )
            .await,
        );
    }
    let mut commits = store.subscribe();

    let done = run(&store, &ada, ingest).await;

    assert_eq!(upserts(&done.patch), count);
    assert_eq!(seed::message_ids(&store, &ada).await.len(), count);
    let mut said = 0;
    while commits.try_recv().is_ok() {
        said += 1;
    }
    assert_eq!(said, 3, "one commit for each chunk of the batch");
}

#[tokio::test]
async fn a_chunk_that_fails_leaves_the_chunks_before_it() {
    let (_dir, store, ada) = ada().await;
    let size = mail_logic::ingest::CHUNK;
    let mut ingest = nothing(&ada, "INBOX");
    for n in 1..=size + 10 {
        ingest.messages.push(
            arrival(
                &store,
                &ada,
                n as u128,
                imap("INBOX", u32::try_from(n).unwrap()),
            )
            .await,
        );
    }
    // An address in a folder the account does not have: the second chunk cannot be written.
    ingest.messages[size + 5].remote = imap("Missing", 1);

    let failed = super::ingest(&store, &ada, ingest, &[], seed::at(10))
        .await
        .unwrap_err();

    assert_eq!(failed.chunk, 1);
    assert!(matches!(
        failed.source,
        mail_store::StoreError::NotFound { .. }
    ));
    assert_eq!(upserts(&failed.written.patch), size);
    assert_eq!(seed::message_ids(&store, &ada).await.len(), size);
}

#[tokio::test]
async fn a_key_that_changes_nothing_is_not_said_to_have_changed() {
    let (_dir, store, ada) = ada().await;
    let row = Row::KeyLearned(Taught::Autocrypt {
        sighting: Sighting {
            address: "sender@example.test".to_owned(),
            at: seed::at(1),
            header: None,
        },
        key: None,
    });

    let done = super::ingest(&store, &ada, nothing(&ada, "INBOX"), &[row], seed::at(10))
        .await
        .unwrap();

    assert!(!done.keys_changed);
}
