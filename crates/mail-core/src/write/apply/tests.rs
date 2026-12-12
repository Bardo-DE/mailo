use mail_domain::{
    AccountId, Change, ChangeId, Draft, FollowUp, Hue, IsDefault, Label, LabelId, LabelOrigin,
    MailboxRef, MailboxRole, Membership, Message, MessageId, Mute, Patch, Pin, ReadState,
    RemoteRef, Snooze, Star, ThreadId,
};
use mail_store::testing::{self, Table, at, id};
use mail_store::{Store, draft, folder, label, message, thread};

use super::apply;

struct Seed {
    _dir: tempfile::TempDir,
    store: Store,
    ada: AccountId,
    thread: ThreadId,
    /// Two unread messages of one thread, in the inbox.
    messages: [MessageId; 2],
}

async fn seed() -> Seed {
    let (dir, store) = testing::open().await;
    let ada = id("ada");
    testing::add(&store, &ada, "ada@example.test").await;
    testing::folders(&store, &ada, &["INBOX"]).await;
    let thread = ThreadId::generate();
    let records = [
        testing::record(&ada, thread, 1),
        testing::record(&ada, thread, 2),
    ];
    testing::put(&store, &records).await;
    Seed {
        _dir: dir,
        store,
        ada,
        thread,
        messages: [records[0].id, records[1].id],
    }
}

/// Applies `changes` as one patch and commits it.
async fn run(seed: &Seed, changes: Vec<Change>) {
    let mut write = seed.store.write().await.unwrap();
    let patch = Patch {
        id: ChangeId::generate(),
        changes,
    };
    apply(&mut write, &seed.ada, &patch, at(9_000_000))
        .await
        .unwrap();
    write.commit().await.unwrap();
}

async fn stored(seed: &Seed, id: MessageId) -> Option<message::Stored> {
    let mut read = seed.store.read().await.unwrap();
    message::get(&mut read, id).await.unwrap()
}

async fn row(seed: &Seed) -> mail_store::thread::ThreadRow {
    let mut read = seed.store.read().await.unwrap();
    thread::get(&mut read, seed.thread).await.unwrap().unwrap()
}

async fn label_of(seed: &Seed, id: LabelId) -> Option<Label> {
    let mut read = seed.store.read().await.unwrap();
    label::get(&mut read, id).await.unwrap()
}

async fn subject_of(seed: &Seed, id: mail_domain::DraftId) -> Option<String> {
    let mut read = seed.store.read().await.unwrap();
    draft::get(&mut read, id)
        .await
        .unwrap()
        .map(|held| held.subject)
}

async fn has_folder(seed: &Seed, path: &str) -> bool {
    let mut read = seed.store.read().await.unwrap();
    folder::get(&mut read, &seed.ada, path)
        .await
        .unwrap()
        .is_some()
}

#[tokio::test]
async fn a_message_is_marked_read_starred_flagged_and_filed() {
    let seed = seed().await;
    let [first, second] = seed.messages;
    run(
        &seed,
        vec![
            Change::MessageRead(first, ReadState::Read),
            Change::MessageStar(first, Star::Starred),
            Change::MessageFlag(first, Hue::Blue),
            Change::MessageMailbox(second, MailboxRole::Archive),
        ],
    )
    .await;
    let first = stored(&seed, first).await.unwrap().record;
    assert_eq!(
        (first.read, first.star, first.flag),
        (ReadState::Read, Star::Starred, Hue::Blue)
    );
    assert_eq!(
        stored(&seed, second).await.unwrap().record.role,
        MailboxRole::Archive
    );
}

#[tokio::test]
async fn a_label_is_put_on_a_message_and_taken_off() {
    let seed = seed().await;
    let [first, _] = seed.messages;
    let work = testing::label(&seed.store, &seed.ada, "Work").await;
    run(
        &seed,
        vec![Change::MessageLabel(first, work, Membership::In)],
    )
    .await;
    assert_eq!(
        stored(&seed, first).await.unwrap().record.labels,
        vec![work]
    );
    run(
        &seed,
        vec![Change::MessageLabel(first, work, Membership::Out)],
    )
    .await;
    assert!(stored(&seed, first).await.unwrap().record.labels.is_empty());
}

#[tokio::test]
async fn a_thread_is_snoozed_pinned_muted_and_reminded() {
    let seed = seed().await;
    let (snooze, follow_up) = (
        Snooze::Until(at(86_400_000)),
        FollowUp::Until {
            at: at(5_000),
            set: at(1_000),
        },
    );
    run(
        &seed,
        vec![
            Change::ThreadSnooze(seed.thread, snooze),
            Change::ThreadPin(seed.thread, Pin::Rank(3)),
            Change::ThreadMute(seed.thread, Mute::Muted),
            Change::ThreadFollowUp(seed.thread, follow_up),
        ],
    )
    .await;
    let row = row(&seed).await;
    assert_eq!(
        (row.snooze, row.pin, row.mute, row.follow_up),
        (snooze, Pin::Rank(3), Mute::Muted, follow_up)
    );
}

#[tokio::test]
async fn a_change_to_a_thread_that_is_gone_is_passed_over() {
    let seed = seed().await;
    run(
        &seed,
        vec![Change::ThreadPin(ThreadId::generate(), Pin::Rank(1))],
    )
    .await;
}

#[tokio::test]
async fn a_message_not_held_is_written_and_a_deleted_one_comes_back() {
    let seed = seed().await;
    let fresh = Message::from(testing::record(&seed.ada, seed.thread, 5));
    run(&seed, vec![Change::MessageUpsert(Box::new(fresh.clone()))]).await;
    assert_eq!(
        stored(&seed, fresh.id).await.unwrap().record.subject,
        "Subject 5"
    );

    run(&seed, vec![Change::MessageDelete(fresh.id)]).await;
    assert!(stored(&seed, fresh.id).await.is_none());
    run(&seed, vec![Change::MessageUpsert(Box::new(fresh.clone()))]).await;
    assert_eq!(stored(&seed, fresh.id).await.unwrap().record.id, fresh.id);
}

#[tokio::test]
async fn a_message_held_is_given_the_state_of_its_upsert_and_keeps_its_headers() {
    let seed = seed().await;
    let [first, _] = seed.messages;
    let mut upserted = Message::from(stored(&seed, first).await.unwrap().record);
    upserted.read = ReadState::Read;
    upserted.star = Star::Starred;
    upserted.subject = "rewritten".to_owned();
    run(&seed, vec![Change::MessageUpsert(Box::new(upserted))]).await;
    let held = stored(&seed, first).await.unwrap().record;
    assert_eq!((held.read, held.star), (ReadState::Read, Star::Starred));
    assert_eq!(held.subject, "Subject 1");
}

#[tokio::test]
async fn deleting_a_message_drops_its_server_addresses() {
    let seed = seed().await;
    let [first, second] = seed.messages;
    let remote = |uid| RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid,
    };
    let mut write = seed.store.write().await.unwrap();
    mail_store::remote::put(&mut write, &seed.ada, &remote(1), first)
        .await
        .unwrap();
    mail_store::remote::put(&mut write, &seed.ada, &remote(2), second)
        .await
        .unwrap();
    write.commit().await.unwrap();

    run(&seed, vec![Change::MessageDelete(first)]).await;
    assert!(stored(&seed, first).await.is_none());
    assert_eq!(testing::count(&seed.store, Table::RemoteImap).await, 1);
}

#[tokio::test]
async fn a_label_is_written_renamed_recoloured_and_removed() {
    let seed = seed().await;
    let wanted = Label {
        id: LabelId::generate(),
        account: seed.ada.clone(),
        name: "Travel".to_owned(),
        color: None,
        origin: LabelOrigin::User,
    };
    run(&seed, vec![Change::LabelUpsert(wanted.clone())]).await;
    assert_eq!(label_of(&seed, wanted.id).await, Some(wanted.clone()));

    let changed = Label {
        name: "Trips".to_owned(),
        color: Some(Hue::Green),
        ..wanted.clone()
    };
    run(&seed, vec![Change::LabelUpsert(changed.clone())]).await;
    assert_eq!(label_of(&seed, wanted.id).await, Some(changed));

    run(&seed, vec![Change::LabelRemove(wanted.id)]).await;
    assert_eq!(label_of(&seed, wanted.id).await, None);
}

#[tokio::test]
async fn a_draft_is_written_replaced_and_deleted() {
    let seed = seed().await;
    let identity = testing::add_identity(
        &seed.store,
        &seed.ada,
        "ada@example.test",
        IsDefault::Default,
    )
    .await;
    let mut wanted = Draft::from(testing::draft(&seed.ada, identity, "first", 10));
    run(&seed, vec![Change::DraftUpsert(Box::new(wanted.clone()))]).await;
    assert_eq!(subject_of(&seed, wanted.id).await.as_deref(), Some("first"));

    wanted.subject = "second".to_owned();
    run(&seed, vec![Change::DraftUpsert(Box::new(wanted.clone()))]).await;
    assert_eq!(
        subject_of(&seed, wanted.id).await.as_deref(),
        Some("second")
    );

    run(&seed, vec![Change::DraftDelete(wanted.id)]).await;
    assert_eq!(subject_of(&seed, wanted.id).await, None);
}

#[tokio::test]
async fn a_folder_is_listed_renamed_and_removed() {
    let seed = seed().await;
    let listed = testing::folder(&seed.ada, "Work", None);
    let mailbox = |path: &str| MailboxRef {
        account: seed.ada.clone(),
        path: path.to_owned(),
    };
    run(&seed, vec![Change::FolderUpsert(listed)]).await;
    assert!(has_folder(&seed, "Work").await);

    run(
        &seed,
        vec![Change::FolderRename {
            from: mailbox("Work"),
            to: "Job".to_owned(),
            delimiter: Some('/'),
        }],
    )
    .await;
    assert!(!has_folder(&seed, "Work").await);
    assert!(has_folder(&seed, "Job").await);

    run(&seed, vec![Change::FolderRemove(mailbox("Job"))]).await;
    assert!(!has_folder(&seed, "Job").await);
}
