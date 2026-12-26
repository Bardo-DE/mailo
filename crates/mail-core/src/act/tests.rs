use super::*;
use crate::support_tests::{account, at, caps, message, remember};
use mail_store::outbox::Settle;
use mail_store::testing::{add, clear_outbox, folders, open, outbox_ops, refuse_outbox_writes};
use tempfile::TempDir;

/// The messages of the conversation `thread`.
async fn messages_of(store: &Store, thread: ThreadId) -> Vec<Message> {
    let mut read = store.read().await.unwrap();
    crate::read::conversation(&mut read, thread)
        .await
        .unwrap()
        .expect("the conversation is here")
        .1
}

/// Message `n` of [`message`], which the server holds as `uid` of the inbox.
async fn addressed(store: &Store, uid: u32, n: u128) {
    let held = message(n, "", "", 0, ReadState::Read, Star::Unstarred);
    let mut write = store.write().await.unwrap();
    mail_store::remote::put(
        &mut write,
        &account(),
        &RemoteRef::Imap {
            mailbox: "INBOX".to_owned(),
            uidvalidity: 1,
            uid,
        },
        held.id,
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
}

/// A store whose server files into named folders, holding one message in the inbox, and a label
/// the folder `Projects` is.
async fn store_with_a_copy_target() -> (TempDir, Store, ThreadId, LabelId) {
    let (dir, store) = open().await;
    add(&store, &account(), "me@example.test").await;
    let caps = AccountCaps {
        archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
        ..caps()
    };
    let mut write = store.write().await.unwrap();
    mail_store::account::put_caps(&mut write, &account(), &caps)
        .await
        .unwrap();
    write.commit().await.unwrap();
    remember(&store, 1, "Hello", "Body", 0).await;
    // The server holds it, so work on it is queued for the server: a message with no address
    // there has nothing to tell the server about.
    folders(&store, &account(), &["INBOX"]).await;
    addressed(&store, 1, 1).await;
    folders(&store, &account(), &["Projects"]).await;
    let mut write = store.write().await.unwrap();
    let projects = crate::folder::label_of(&mut write, &account(), "Projects", at(1))
        .await
        .unwrap();
    write.commit().await.unwrap();
    let thread = message(1, "", "", 0, ReadState::Read, Star::Unstarred).thread;
    (dir, store, thread, projects)
}

async fn copies_queued(store: &Store) -> usize {
    outbox_ops(store, &account())
        .await
        .iter()
        .filter(|op| matches!(op, ProtoOp::Copy { .. }))
        .count()
}

/// Delete forever what `thread` holds in Trash or Spam, in a write of its own.
async fn destroyed(store: &Store, thread: ThreadId) -> Result<Vec<MessageId>, CoreError> {
    let mut write = store.write().await.unwrap();
    let gone = destroy(&mut write, On::Conversation(thread)).await;
    write.commit().await.unwrap();
    gone
}

/// A copy still waiting for the server is withdrawn with its undo; one the server has made stays
/// made, and an undo that would only put it back at the next sync is refused, with nothing
/// changed here.
#[tokio::test]
async fn a_copy_is_taken_back_only_while_it_is_still_waiting_for_the_server() {
    let (_dir, store, thread, projects) = store_with_a_copy_target().await;
    let in_projects = async |store: &Store| {
        messages_of(store, thread)
            .await
            .iter()
            .all(|m| m.labels.contains(&projects))
    };

    let waiting = perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::Copy(projects),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("copied");
    assert_eq!(copies_queued(&store).await, 1);
    assert!(in_projects(&store).await);
    assert!(
        take_back(&store, &waiting).await.is_ok(),
        "refused while it was waiting"
    );
    assert!(!in_projects(&store).await);
    assert_eq!(
        copies_queued(&store).await,
        0,
        "still queued after its undo"
    );

    let sent = perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::Copy(projects),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("copied again");
    // The server took it: nothing waits.
    clear_outbox(&store).await;
    assert!(
        take_back(&store, &sent).await.is_err(),
        "taken back after the server made it"
    );
    assert!(
        in_projects(&store).await,
        "the copy was taken out of its folder"
    );
}

/// A store whose account keeps its mail on this computer alone, holding one message that the
/// store has an address for, as if it had once been on a server: the account decides, not the
/// address.
async fn local_store() -> (TempDir, Store, ThreadId) {
    let (dir, store, thread, _) = store_with_a_copy_target().await;
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Local,
        outgoing: Outgoing::Nowhere,
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    let mut write = store.write().await.unwrap();
    mail_store::account::update_plan(&mut write, &account(), &plan)
        .await
        .unwrap();
    write.commit().await.unwrap();
    (dir, store, thread)
}

async fn queued(store: &Store) -> usize {
    outbox_ops(store, &account()).await.len()
}

#[tokio::test]
async fn an_act_on_an_account_with_a_server_queues_its_half_and_one_without_queues_none() {
    let (_dir, server, thread, _) = store_with_a_copy_target().await;
    perform(
        &server,
        mail_domain::On::Conversation(thread),
        Op::Archive,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("archived");
    assert_eq!(queued(&server).await, 1);

    let (_dir, local, thread) = local_store().await;
    let undo = perform(
        &local,
        mail_domain::On::Conversation(thread),
        Op::Archive,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("archived");
    assert_eq!(
        queued(&local).await,
        0,
        "a local account's outbox is never drained"
    );
    assert!(take_back(&local, &undo).await.is_ok());
    assert_eq!(queued(&local).await, 0);
}

#[tokio::test]
async fn a_deletion_on_an_account_without_a_server_tells_no_one() {
    let (_dir, store, thread) = local_store().await;
    let trashed = perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::Trash,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("trashed");
    assert!(trashed.remote.is_none() || queued(&store).await == 0);
    let gone = destroyed(&store, thread).await.expect("deleted");
    assert_eq!(gone.len(), 1);
    assert_eq!(queued(&store).await, 0);
    let mut read = store.read().await.unwrap();
    assert!(
        crate::read::thread(&mut read, thread)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_deletion_is_queued_with_the_addresses_it_removes() {
    let (_dir, store, thread, _) = store_with_a_copy_target().await;
    perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::Trash,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("trashed");
    clear_outbox(&store).await;
    let gone = destroyed(&store, thread).await.expect("deleted");
    assert_eq!(gone.len(), 1);
    let ops = outbox_ops(&store, &account()).await;
    assert!(
        matches!(&ops[..], [ProtoOp::Destroy { remotes }] if remotes.len() == 1),
        "queued {ops:?}"
    );
}

/// What the system's own changes (a snooze waking, a follow-up) write: the change here, the
/// server told nothing, and nothing handed back to take it back with.
#[tokio::test]
async fn a_change_the_system_makes_is_local_and_leaves_the_server_out() {
    let (_dir, store, thread, _) = store_with_a_copy_target().await;
    let system = async |op: Op| {
        let mut write = store.write().await.unwrap();
        crate::snooze::set(&mut write, thread, op, at(5))
            .await
            .unwrap();
        write.commit().await.unwrap();
    };
    system(Op::SetSnooze(Snooze::Until(at(900)))).await;
    let mut read = store.read().await.unwrap();
    assert_eq!(
        crate::read::summary(&mut read, thread)
            .await
            .unwrap()
            .unwrap()
            .snooze,
        Snooze::Until(at(900))
    );
    drop(read);
    assert_eq!(queued(&store).await, 0);
}

/// A filing taken back before the server heard of it is taken out of the outbox: exactly its
/// own entry, and not another message's.
#[tokio::test]
async fn taking_back_a_move_withdraws_its_own_entry_and_no_other() {
    let (_dir, store, thread, projects) = store_with_a_copy_target().await;
    remember(&store, 2, "Other", "Body", 1).await;
    addressed(&store, 2, 2).await;
    let other = message(2, "", "", 0, ReadState::Read, Star::Unstarred).thread;
    let first = perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::File(projects),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("filed");
    perform(
        &store,
        mail_domain::On::Conversation(other),
        Op::File(projects),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("filed");
    assert_eq!(queued(&store).await, 2);
    assert!(take_back(&store, &first).await.is_ok());
    let left = outbox_ops(&store, &account()).await;
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(matches!(&left[0], ProtoOp::File { .. }));
    assert!(
        messages_of(&store, other)
            .await
            .iter()
            .all(|m| m.mailbox == MailboxRole::Archive),
        "the other is still filed"
    );
}

/// A later operation on the same message was made on top of the move, so the move stays queued
/// and the server keeps it filed.
#[tokio::test]
async fn a_move_stays_queued_when_a_later_operation_acts_on_the_same_message() {
    let (_dir, store, thread, projects) = store_with_a_copy_target().await;
    let filed = perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::File(projects),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("filed");
    perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::SetRead(ReadState::Unread),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("marked");
    assert_eq!(queued(&store).await, 2);
    assert!(take_back(&store, &filed).await.is_ok());
    let ops = outbox_ops(&store, &account()).await;
    assert!(
        ops.iter().any(|op| matches!(op, ProtoOp::File { .. })),
        "the move was withdrawn from under the later work: {ops:?}"
    );
}

/// An entry the server has been tried with is not withdrawn.
#[tokio::test]
async fn a_move_the_server_has_been_tried_with_is_not_withdrawn() {
    let (_dir, store, thread, projects) = store_with_a_copy_target().await;
    let filed = perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::File(projects),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("filed");
    let mut write = store.write().await.unwrap();
    let entry = mail_store::outbox::due(&mut write, &account(), queue_horizon())
        .await
        .unwrap()
        .remove(0);
    mail_store::outbox::settle(
        &mut write,
        entry.id,
        Settle::Failed {
            reason: "offline".to_owned(),
            retry: Retry::Now,
        },
        at(1),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    assert!(take_back(&store, &filed).await.is_ok());
    let ops = outbox_ops(&store, &account()).await;
    assert!(
        ops.iter().any(|op| matches!(op, ProtoOp::File { .. })),
        "{ops:?}"
    );
}

/// Work that could not be queued is in no outbox: nothing would retry it or say so, and the next
/// sync would put the conversation back without a word. So neither half is done.
#[tokio::test]
async fn an_act_or_an_undo_the_server_cannot_be_told_is_not_done_here_either() {
    let (_dir, store, thread, _) = store_with_a_copy_target().await;
    let role = async |store: &Store| messages_of(store, thread).await[0].mailbox;

    let archived = perform(
        &store,
        mail_domain::On::Conversation(thread),
        Op::Archive,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("archived");
    // The server took it, so its undo has to be queued too.
    clear_outbox(&store).await;
    let there = role(&store).await;
    assert_ne!(there, MailboxRole::Inbox);
    refuse_outbox_writes(&store).await;
    assert!(
        take_back(&store, &archived).await.is_err(),
        "said to be taken back"
    );
    assert_eq!(role(&store).await, there, "taken back here alone");

    let (_dir, store, thread, _) = store_with_a_copy_target().await;
    refuse_outbox_writes(&store).await;
    assert!(
        perform(
            &store,
            mail_domain::On::Conversation(thread),
            Op::Archive,
            mail_logic::erase::Delete::ToTrash,
            jiff::Timestamp::now()
        )
        .await
        .is_err(),
        "said to be done"
    );
    assert_eq!(
        messages_of(&store, thread).await[0].mailbox,
        MailboxRole::Inbox,
        "archived here alone"
    );
}
