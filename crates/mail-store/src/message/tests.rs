use mail_domain::{
    Address, Attendance, ContentId, InviteAnswer, MailboxRole, Membership, MessageKey, ReadState,
    ReceiptAnswer, Star, ThreadId,
};
use sqlx::{AssertSqlSafe, Row};

use super::*;
use crate::codec::Word;
use crate::fixture::{self, at, blob, committed, hash, id, label, open, person, record, rfc};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Store, Touched, thread};

async fn account() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    (dir, store, ada)
}

fn part(name: &str, size: u64, content: Content) -> Part {
    Part {
        name: Some(name.to_owned()),
        mime: "application/octet-stream".to_owned(),
        size,
        inline: Inline::Attached,
        content,
    }
}

async fn thread_row(store: &Store, id: ThreadId) -> thread::ThreadRow {
    let mut read = store.read().await.unwrap();
    thread::get(&mut read, id).await.unwrap().unwrap()
}

async fn count(store: &Store, table: &'static str) -> i64 {
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(read.connection())
        .await
        .unwrap()
}

/// How the engine runs `sql`, one line a step.
async fn plan(store: &Store, sql: &str) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    sqlx::query(AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
        .fetch_all(read.connection())
        .await
        .unwrap()
        .iter()
        .map(|row| row.try_get::<String, _>("detail").unwrap())
        .collect()
}

/// No step reads a whole table: each walks an index or searches one.
fn assert_no_table_scan(plan: &[String]) {
    for step in plan {
        // `a` is the subquery of a thread's aggregates, which is not a table.
        let whole =
            step.starts_with("SCAN") && !step.contains("INDEX") && !step.starts_with("SCAN a");
        assert!(!whole, "reads a whole table: {plan:#?}");
    }
}

/// Counts what is done to the `thread` table from here on, per thread, on the writer.
async fn watch_threads(store: &Store) {
    committed!(store, w => {
        sqlx::query("CREATE TEMP TABLE refreshed (thread BLOB)")
            .execute(w.connection())
            .await
            .unwrap();
        sqlx::query(
            "CREATE TEMP TRIGGER refreshing AFTER UPDATE ON main.thread \
             BEGIN INSERT INTO refreshed VALUES (new.id); END",
        )
        .execute(w.connection())
        .await
        .unwrap();
    });
}

async fn refreshed(store: &Store) -> i64 {
    let mut write = store.write().await.unwrap();
    sqlx::query_scalar("SELECT count(*) FROM refreshed")
        .fetch_one(write.connection())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_message_is_written_whole_and_read_back_as_it_was() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let receipts = label(&store, &ada, "Receipts").await;
    let mut m = record(&ada, thread, 1);
    m.in_reply_to = Some(rfc("root@example.test"));
    m.references = vec![rfc("root@example.test"), rfc("mid@example.test")];
    m.reply_to = vec![person("list@example.test")];
    m.cc = vec![Address::named(
        "Carol",
        "carol@example.test".parse().unwrap(),
    )];
    m.bcc = vec![person("dave@example.test")];
    m.labels = vec![receipts];
    m.star = Star::Starred;
    m.flag = mail_domain::Hue::Blue;
    m.body = Body::Whole {
        raw: hash(1),
        text: Some("hello there".to_owned()),
    };
    m.parts = vec![
        part("a.pdf", 100, Content::Held(hash(2))),
        Part {
            name: None,
            mime: "image/png".to_owned(),
            size: 10,
            inline: Inline::Embedded {
                cid: ContentId::parse("logo@example.test").unwrap(),
            },
            content: Content::InRaw(1),
        },
        part("big.zip", 1_000, Content::Remote("2".parse().unwrap())),
    ];
    fixture::put(&store, std::slice::from_ref(&m)).await;

    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, m.id).await.unwrap().unwrap();
    assert_eq!(stored.record, m);
    assert_eq!(stored.size, "hello there".len() as u64 + 1_110);
    assert_eq!(stored.server_size, None);
    assert_eq!(stored.stored_at, at(5_000_000));
    assert_eq!(of_thread(&mut read, thread).await.unwrap(), vec![stored]);
    assert_eq!(get(&mut read, MessageId::generate()).await.unwrap(), None);
}

#[tokio::test]
async fn each_kind_of_key_finds_its_message_and_a_held_message_is_not_written_again() {
    let (_dir, store, ada) = account().await;
    let by_rfc = record(&ada, ThreadId::generate(), 1);
    let mut by_gmail = record(&ada, ThreadId::generate(), 2);
    // A Gmail id whose top bit is set reads back whole.
    by_gmail.key = MessageKey::Gmail(u64::MAX - 5);
    by_gmail.rfc_message_id = None;
    let mut by_digest = record(&ada, ThreadId::generate(), 3);
    by_digest.key = MessageKey::Synthetic([7; 32]);
    by_digest.rfc_message_id = None;
    fixture::put(
        &store,
        &[by_rfc.clone(), by_gmail.clone(), by_digest.clone()],
    )
    .await;

    let mut again = by_rfc.clone();
    again.id = MessageId::generate();
    again.read = ReadState::Read;
    let (puts, _) = committed!(store, w => {
        let mut puts = Vec::new();
        for record in [&again, &by_gmail, &by_digest] {
            let mut record = (*record).clone();
            record.id = MessageId::generate();
            puts.push(put(&mut w, &record, at(9)).await.unwrap());
        }
        puts
    });
    assert_eq!(puts, [by_rfc.id, by_gmail.id, by_digest.id].map(Put::Held));
    assert_eq!(count(&store, "message").await, 3);
    assert_eq!(count(&store, "thread").await, 3);

    let mut read = store.read().await.unwrap();
    for held in [&by_rfc, &by_gmail, &by_digest] {
        assert_eq!(
            by_key(&mut read, &ada, &held.key).await.unwrap(),
            Some(held.id)
        );
        assert!(holds(&mut read, &ada, &held.key).await.unwrap());
    }
    let other = MessageKey::Gmail(1);
    assert!(!holds(&mut read, &ada, &other).await.unwrap());
    let bob = id("bob");
    drop(read);
    fixture::add(&store, &bob, "bob@example.test").await;
    let mut read = store.read().await.unwrap();
    assert_eq!(
        by_key(&mut read, &bob, &by_rfc.key).await.unwrap(),
        None,
        "keys are the account's"
    );
    // What was held was not changed by the second arrival.
    let stored = get(&mut read, by_rfc.id).await.unwrap().unwrap();
    assert_eq!(stored.record, by_rfc);
}

#[tokio::test]
async fn a_message_held_by_its_headers_is_filled_in_when_it_arrives_whole() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let headers = record(&ada, thread, 1);
    fixture::put(&store, std::slice::from_ref(&headers)).await;
    assert_eq!(thread_row(&store, thread).await.size, 0);

    let mut whole = headers.clone();
    whole.id = MessageId::generate();
    whole.read = ReadState::Read;
    whole.body = Body::Whole {
        raw: hash(1),
        text: Some("twelve bytes".to_owned()),
    };
    whole.parts = vec![part("a.txt", 40, Content::Held(hash(2)))];
    let (puts, topics) = committed!(store, w => {
        blob(&mut w, hash(1)).await;
        blob(&mut w, hash(2)).await;
        put_all(&mut w, std::slice::from_ref(&whole), at(9)).await.unwrap()
    });
    assert_eq!(puts, vec![Put::Filled(headers.id)]);
    assert!(topics.threads.contains(&thread));

    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, headers.id).await.unwrap().unwrap();
    assert_eq!(stored.record.body, whole.body);
    assert_eq!(stored.record.parts, whole.parts);
    assert_eq!(
        stored.record.read,
        ReadState::Unread,
        "the body says nothing of the flags"
    );
    assert_eq!(stored.stored_at, at(5_000_000), "first stored stands");
    assert_eq!(stored.size, 52);
    let row = thread::get(&mut read, thread).await.unwrap().unwrap();
    assert_eq!(
        (row.size, row.attached_count, row.message_count),
        (52, 1, 1)
    );
}

#[tokio::test]
async fn a_message_found_in_a_folder_moves_to_the_inbox_when_it_arrives_there() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut archived = record(&ada, thread, 1);
    archived.role = MailboxRole::Archive;
    fixture::put(&store, std::slice::from_ref(&archived)).await;

    let mut arrival = archived.clone();
    arrival.id = MessageId::generate();
    arrival.role = MailboxRole::Inbox;
    let (puts, _) = committed!(store, w => put_all(&mut w, &[arrival], at(9)).await.unwrap());
    assert_eq!(puts, vec![Put::Held(archived.id)]);
    let row = thread_row(&store, thread).await;
    assert_eq!(row.mailboxes, [MailboxRole::Inbox].into_iter().collect());

    // The other way round says nothing about leaving the inbox.
    let mut copy = archived.clone();
    copy.id = MessageId::generate();
    copy.role = MailboxRole::Archive;
    committed!(store, w => put_all(&mut w, &[copy], at(9)).await.unwrap());
    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, archived.id).await.unwrap().unwrap();
    assert_eq!(stored.record.role, MailboxRole::Inbox);
}

#[tokio::test]
async fn flags_change_where_they_differ_and_a_thread_is_refreshed_once_for_all_of_its_messages() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let records: Vec<_> = (1..=5).map(|n| record(&ada, thread, n)).collect();
    fixture::put(&store, &records).await;
    let ids: Vec<MessageId> = records.iter().map(|m| m.id).collect();
    assert_eq!(thread_row(&store, thread).await.unread_count, 5);
    watch_threads(&store).await;

    let (changed, topics) =
        committed!(store, w => set_read(&mut w, &ids[..4], ReadState::Read).await.unwrap());
    assert_eq!(changed, ids[..4].to_vec());
    assert_eq!(
        topics.threads,
        Touched::Some([thread].into_iter().collect())
    );
    assert_eq!(refreshed(&store).await, 1);
    assert_eq!(thread_row(&store, thread).await.unread_count, 1);

    let (again, topics) =
        committed!(store, w => set_read(&mut w, &ids[..4], ReadState::Read).await.unwrap());
    assert!(again.is_empty(), "nothing differed");
    assert!(topics.is_empty(), "and nothing was said");

    // The colour is the newest starred message's.
    committed!(store, w => {
        set_star(&mut w, &ids[..2], Star::Starred).await.unwrap();
        set_flag(&mut w, &[(ids[0], Hue::Green), (ids[1], Hue::Blue)]).await.unwrap();
    });
    let row = thread_row(&store, thread).await;
    assert_eq!((row.starred_count, row.flag), (2, Hue::Blue));
    committed!(store, w => set_star(&mut w, &ids[1..2], Star::Unstarred).await.unwrap());
    assert_eq!(thread_row(&store, thread).await.flag, Hue::Green);
    committed!(store, w => set_star(&mut w, &ids[..1], Star::Unstarred).await.unwrap());
    let row = thread_row(&store, thread).await;
    assert_eq!((row.starred_count, row.star()), (0, Star::Unstarred));
}

#[tokio::test]
async fn what_a_server_says_of_flags_changes_only_what_differs() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let records: Vec<_> = (1..=3).map(|n| record(&ada, thread, n)).collect();
    fixture::put(&store, &records).await;
    let [a, b, c] = [records[0].id, records[1].id, records[2].id];
    let (changed, _) = committed!(store, w => sync_flags(
        &mut w,
        &[
            (a, ReadState::Unread, Star::Unstarred),
            (b, ReadState::Read, Star::Unstarred),
            (c, ReadState::Read, Star::Starred),
        ],
    )
    .await
    .unwrap());
    assert_eq!(changed, vec![b, c]);
    let row = thread_row(&store, thread).await;
    assert_eq!((row.unread_count, row.starred_count), (1, 1));
}

#[tokio::test]
async fn a_message_is_binned_from_the_time_it_enters_trash_or_spam_and_not_after_it_leaves() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let kept = record(&ada, thread, 1);
    let gone = record(&ada, thread, 2);
    let mut spam = record(&ada, ThreadId::generate(), 3);
    spam.role = MailboxRole::Spam;
    fixture::put(&store, &[kept.clone(), gone.clone(), spam.clone()]).await;

    committed!(store, w => {
        set_role(&mut w, &[gone.id], MailboxRole::Trash, at(100)).await.unwrap();
        // Not in Trash, so not erased soon; in Trash, so.
        erase_soon(&mut w, &[kept.id], at(200)).await.unwrap();
        erase_soon(&mut w, &[gone.id], at(200)).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    let binned_now = binned(&mut read).await.unwrap();
    assert_eq!(
        binned_now
            .iter()
            .map(|b| (b.message, b.role, b.since, b.soon))
            .collect::<Vec<_>>(),
        vec![
            (gone.id, MailboxRole::Trash, at(100), true),
            (spam.id, MailboxRole::Spam, at(5_000_000), false),
        ]
    );
    drop(read);
    let row = thread_row(&store, thread).await;
    assert_eq!(
        row.mailboxes,
        [MailboxRole::Inbox, MailboxRole::Trash]
            .into_iter()
            .collect()
    );

    let (changed, _) = committed!(store, w => set_role(&mut w, &[gone.id, kept.id], MailboxRole::Inbox, at(300)).await.unwrap());
    assert_eq!(changed, vec![gone.id], "the other was in the inbox already");
    let mut read = store.read().await.unwrap();
    assert_eq!(binned(&mut read).await.unwrap().len(), 1);
    drop(read);
    assert_eq!(
        thread_row(&store, thread).await.mailboxes,
        [MailboxRole::Inbox].into_iter().collect()
    );
}

#[tokio::test]
async fn a_label_on_a_message_is_on_its_thread_until_the_last_message_with_it_loses_it() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let records: Vec<_> = (1..=2).map(|n| record(&ada, thread, n)).collect();
    fixture::put(&store, &records).await;
    let [a, b] = [records[0].id, records[1].id];
    let receipts = label(&store, &ada, "Receipts").await;
    let travel = label(&store, &ada, "Travel").await;

    let (changed, topics) = committed!(store, w => change_labels(
        &mut w,
        &[
            (a, receipts, Membership::In),
            (b, receipts, Membership::In),
            (a, receipts, Membership::In),
            (b, travel, Membership::In),
        ],
    )
    .await
    .unwrap());
    assert_eq!(changed, vec![a, b]);
    assert!(topics.areas.contains(Areas::LABELS));
    let mut expected = vec![receipts, travel];
    expected.sort();
    assert_eq!(thread_row(&store, thread).await.labels, expected);

    committed!(store, w => change_labels(&mut w, &[(a, receipts, Membership::Out)]).await.unwrap());
    assert_eq!(
        thread_row(&store, thread).await.labels,
        expected,
        "b still has it"
    );
    committed!(store, w => change_labels(&mut w, &[(b, receipts, Membership::Out)]).await.unwrap());
    assert_eq!(thread_row(&store, thread).await.labels, vec![travel]);

    let mut write = store.write().await.unwrap();
    let refused = change_labels(&mut write, &[(a, LabelId::generate(), Membership::In)]).await;
    assert!(matches!(refused, Err(StoreError::Conflict { .. })));
}

#[tokio::test]
async fn deleting_messages_refreshes_their_thread_and_removes_it_with_the_last_of_them() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let label = label(&store, &ada, "Receipts").await;
    let mut records: Vec<_> = (1..=2).map(|n| record(&ada, thread, n)).collect();
    records[1].labels = vec![label];
    records[1].role = MailboxRole::Sent;
    fixture::put(&store, &records).await;
    let [a, b] = [records[0].id, records[1].id];
    assert_eq!(thread_row(&store, thread).await.newest, b);

    let (gone, topics) =
        committed!(store, w => delete(&mut w, &[b, MessageId::generate()]).await.unwrap());
    assert_eq!(gone, vec![b], "only what was held");
    assert!(topics.threads.contains(&thread));
    let row = thread_row(&store, thread).await;
    assert_eq!((row.message_count, row.newest, row.labels.len()), (1, a, 0));
    assert_eq!(row.mailboxes, [MailboxRole::Inbox].into_iter().collect());

    committed!(store, w => delete(&mut w, &[a]).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(thread::get(&mut read, thread).await.unwrap(), None);
    drop(read);
    for table in [
        "message",
        "thread",
        "thread_role",
        "thread_label",
        "message_address",
        "message_label",
    ] {
        assert_eq!(count(&store, table).await, 0, "{table}");
    }
}

#[tokio::test]
async fn a_part_held_after_the_fact_and_a_size_the_server_gave_reach_the_threads_size() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut whole = record(&ada, thread, 1);
    whole.body = Body::Whole {
        raw: hash(1),
        text: Some("0123456789".to_owned()),
    };
    whole.parts = vec![part(
        "big.zip",
        1_000,
        Content::Remote("2".parse().unwrap()),
    )];
    let headers = record(&ada, ThreadId::generate(), 2);
    fixture::put(&store, &[whole.clone(), headers.clone()]).await;
    assert_eq!(thread_row(&store, thread).await.size, 1_010);

    // The part arrives and is smaller than the server's encoded figure for it.
    committed!(store, w => {
        blob(&mut w, hash(9)).await;
        hold_part(&mut w, whole.id, &"2".parse().unwrap(), hash(9), 700).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, whole.id).await.unwrap().unwrap();
    assert_eq!(stored.size, 710);
    assert_eq!(stored.record.parts[0].content, Content::Held(hash(9)));
    assert_eq!(stored.record.parts[0].size, 700);
    drop(read);
    assert_eq!(
        thread_row(&store, thread).await.size,
        710,
        "the thread sorts by what its newest message now is"
    );

    let mut write = store.write().await.unwrap();
    let missing = hold_part(&mut write, whole.id, &"3".parse().unwrap(), hash(9), 1).await;
    assert!(matches!(
        missing,
        Err(StoreError::NotFound { what: "part" })
    ));
    drop(write);

    let other = headers.thread;
    assert_eq!(thread_row(&store, other).await.size, 0);
    committed!(store, w => hold_server_sizes(
        &mut w,
        &[(headers.id, 5_000), (MessageId::generate(), 1)],
    )
    .await
    .unwrap());
    assert_eq!(thread_row(&store, other).await.size, 5_000);
    // What arrives later sharpens it and never lowers it below what the server said.
    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, headers.id).await.unwrap().unwrap();
    assert_eq!((stored.size, stored.server_size), (5_000, Some(5_000)));
}

#[tokio::test]
async fn a_body_arriving_later_replaces_the_parts_and_sharpens_the_size() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut headers = record(&ada, thread, 1);
    headers.parts = vec![part("a.zip", 300, Content::Remote("2".parse().unwrap()))];
    fixture::put(&store, std::slice::from_ref(&headers)).await;
    committed!(store, w => hold_server_sizes(&mut w, &[(headers.id, 400)]).await.unwrap());
    assert_eq!(thread_row(&store, thread).await.size, 400);

    committed!(store, w => {
        blob(&mut w, hash(1)).await;
        blob(&mut w, hash(2)).await;
        set_body(
            &mut w,
            headers.id,
            hash(1),
            Some("some text"),
            &[part("a.zip", 250, Content::Held(hash(2)))],
        )
        .await
        .unwrap();
    });
    let row = thread_row(&store, thread).await;
    assert_eq!(row.size, 400, "never below what the server said");
    assert_eq!(row.preview.as_deref(), Some("some text"));
    let mut write = store.write().await.unwrap();
    let missing = set_body(&mut write, MessageId::generate(), hash(1), None, &[]).await;
    assert!(matches!(
        missing,
        Err(StoreError::NotFound { what: "message" })
    ));
}

#[tokio::test]
async fn what_the_person_answered_is_kept_with_the_message() {
    let (_dir, store, ada) = account().await;
    let m = record(&ada, ThreadId::generate(), 1);
    fixture::put(&store, std::slice::from_ref(&m)).await;

    let (first, _) = committed!(store, w => answer_receipt(&mut w, m.id, ReceiptAnswer::Declined, at(10)).await.unwrap());
    assert_eq!(first, ReceiptAnswer::Declined);
    let (second, _) = committed!(store, w => answer_receipt(&mut w, m.id, ReceiptAnswer::Sent, at(20)).await.unwrap());
    assert_eq!(second, ReceiptAnswer::Declined, "the first answer stands");

    let accepted = InviteAnswer {
        message: m.id,
        attendance: Attendance::Accepted,
        sequence: 1,
        comment: Some("see you".to_owned()),
        answered_at: at(30),
    };
    let changed_mind = InviteAnswer {
        attendance: Attendance::Declined,
        sequence: 2,
        comment: None,
        answered_at: at(40),
        ..accepted.clone()
    };
    let mut read = store.read().await.unwrap();
    assert_eq!(
        receipt_answer(&mut read, m.id).await.unwrap(),
        Some(ReceiptAnswer::Declined)
    );
    assert_eq!(invite_answer(&mut read, m.id).await.unwrap(), None);
    drop(read);
    committed!(store, w => answer_invite(&mut w, &accepted).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        invite_answer(&mut read, m.id).await.unwrap(),
        Some(accepted)
    );
    drop(read);
    committed!(store, w => answer_invite(&mut w, &changed_mind).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        invite_answer(&mut read, m.id).await.unwrap(),
        Some(changed_mind.clone())
    );
    drop(read);

    let mut write = store.write().await.unwrap();
    let ghost = MessageId::generate();
    assert!(matches!(
        answer_receipt(&mut write, ghost, ReceiptAnswer::Sent, at(1)).await,
        Err(StoreError::NotFound { .. })
    ));
    let lost = InviteAnswer {
        message: ghost,
        ..changed_mind
    };
    assert!(matches!(
        answer_invite(&mut write, &lost).await,
        Err(StoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn messages_a_search_found_are_marked_once_and_only_for_the_account_that_holds_them() {
    let (_dir, store, ada) = account().await;
    let (found, plain) = (ThreadId::generate(), ThreadId::generate());
    let a = record(&ada, found, 1);
    let b = record(&ada, plain, 2);
    fixture::put(&store, &[a.clone(), b.clone()]).await;
    let bob = id("bob");
    fixture::add(&store, &bob, "bob@example.test").await;

    let mut write = store.write().await.unwrap();
    assert!(matches!(
        mark_found(&mut write, &bob, &[b.id, a.id], at(10)).await,
        Err(StoreError::NotFound { .. })
    ));
    mark_found(&mut write, &ada, &[a.id], at(10)).await.unwrap();
    mark_found(&mut write, &ada, &[a.id], at(20)).await.unwrap();
    write.commit().await.unwrap();

    let mut read = store.read().await.unwrap();
    assert_eq!(
        found_in(&mut read, &[plain, found, found]).await.unwrap(),
        vec![found]
    );
    let found_at: Option<i64> = sqlx::query_scalar("SELECT found_at FROM message WHERE id = ?")
        .bind(crate::codec::id_blob(a.id.as_uuid()))
        .fetch_one(read.connection())
        .await
        .unwrap();
    assert_eq!(found_at, Some(10), "the first time stands");

    drop(read);
    let (first, _) = committed!(store, w => mark_contacts_counted(&mut w, a.id).await.unwrap());
    let (second, _) = committed!(store, w => mark_contacts_counted(&mut w, a.id).await.unwrap());
    assert!(first && !second);
    let mut read = store.read().await.unwrap();
    assert!(contacts_counted(&mut read, a.id).await.unwrap());
    assert!(!contacts_counted(&mut read, b.id).await.unwrap());
}

#[tokio::test]
async fn threading_finds_a_conversation_by_an_id_a_message_has_or_one_a_message_names() {
    let (_dir, store, ada) = account().await;
    let (root_thread, mention_thread, gmail_thread) = (
        ThreadId::generate(),
        ThreadId::generate(),
        ThreadId::generate(),
    );
    let root = record(&ada, root_thread, 1);
    let mut reply = record(&ada, mention_thread, 2);
    // Names a message that is not held, which another held message names too.
    reply.references = vec![rfc("unheld@example.test"), rfc("m1@example.test")];
    let mut gmail = record(&ada, gmail_thread, 3);
    gmail.key = MessageKey::Gmail(77);
    fixture::put(&store, &[root.clone(), reply.clone(), gmail.clone()]).await;
    committed!(store, w => {
        sqlx::query("INSERT INTO folder (account, path, subscribed, holds_mail) VALUES (?, 'INBOX', 1, 1)")
            .bind(ada.as_str())
            .execute(w.connection())
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO remote_imap (folder, uidvalidity, uid, message, thrid) \
             SELECT id, 1, 5, ?, '1234' FROM folder WHERE account = ? AND path = 'INBOX'",
        )
        .bind(crate::codec::id_blob(gmail.id.as_uuid()))
        .bind(ada.as_str())
        .execute(w.connection())
        .await
        .unwrap();
    });

    let mut read = store.read().await.unwrap();
    assert_eq!(
        by_rfc_id(&mut read, &ada, &rfc("m1@example.test"))
            .await
            .unwrap(),
        Some(root.id)
    );
    assert_eq!(
        thread_by_rfc_id(&mut read, &ada, &rfc("m2@example.test"))
            .await
            .unwrap(),
        Some(mention_thread)
    );
    assert_eq!(
        by_rfc_id(&mut read, &ada, &rfc("unheld@example.test"))
            .await
            .unwrap(),
        None
    );
    let known = threads_known(
        &mut read,
        &ada,
        &[
            rfc("m1@example.test"),
            rfc("unheld@example.test"),
            rfc("nobody@example.test"),
        ],
        &["1234".to_owned(), "9".to_owned()],
    )
    .await
    .unwrap();
    // A message's own id outranks another's mention of it.
    assert_eq!(
        known.by_rfc_id.get(&rfc("m1@example.test")),
        Some(&root_thread)
    );
    assert_eq!(
        known.by_rfc_id.get(&rfc("unheld@example.test")),
        Some(&mention_thread)
    );
    assert_eq!(known.by_rfc_id.len(), 2);
    assert_eq!(known.by_provider.get("1234"), Some(&gmail_thread));
    assert_eq!(known.by_provider.len(), 1);
}

#[tokio::test]
async fn messages_held_by_their_headers_are_listed_newest_first_and_counted_apart_from_the_rest() {
    let (_dir, store, ada) = account().await;
    let (t1, t2) = (ThreadId::generate(), ThreadId::generate());
    let old = record(&ada, t1, 1);
    let new = record(&ada, t2, 3);
    let mut whole = record(&ada, t1, 2);
    whole.body = Body::Whole {
        raw: hash(1),
        text: None,
    };
    let mut remote = record(&ada, t2, 4);
    remote.body = Body::Whole {
        raw: hash(2),
        text: None,
    };
    remote.parts = vec![part("x", 50, Content::Remote("2".parse().unwrap()))];
    fixture::put(&store, &[old.clone(), whole, new.clone(), remote]).await;

    let mut read = store.read().await.unwrap();
    assert_eq!(
        unfetched(&mut read, &ada, None, 10).await.unwrap(),
        vec![new.id, old.id]
    );
    assert_eq!(
        unfetched(&mut read, &ada, None, 1).await.unwrap(),
        vec![new.id]
    );
    assert_eq!(
        unfetched(&mut read, &ada, Some(at(2_000)), 10)
            .await
            .unwrap(),
        vec![new.id]
    );
    assert_eq!(
        unfetched_in_threads(&mut read, &ada, &[t1], 10)
            .await
            .unwrap(),
        vec![(t1, old.id)]
    );
    assert_eq!(
        unfetched_in_threads(&mut read, &ada, &[t1, t2], 10)
            .await
            .unwrap(),
        vec![(t2, new.id), (t1, old.id)]
    );
    assert!(
        unfetched_in_threads(&mut read, &ada, &[], 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        offline(&mut read, &ada).await.unwrap(),
        Offline {
            messages: 4,
            held: 1,
            parts_remote: 1,
            remote_bytes: 50
        }
    );
}

#[tokio::test]
async fn a_sender_is_replied_to_when_one_of_the_accounts_has_written_to_them() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut from_bob = record(&ada, thread, 1);
    from_bob.from = Some(Address::named("Bob B", "Bob@Example.test".parse().unwrap()));
    from_bob.to = vec![person("ada@example.test")];
    let mut to_bob = record(&ada, thread, 2);
    to_bob.from = Some(person("ADA@example.test"));
    to_bob.to = vec![person("bob@example.test")];
    to_bob.cc = vec![person("carol@example.test")];
    let mut from_dave = record(&ada, ThreadId::generate(), 3);
    from_dave.from = Some(person("dave@example.test"));
    let mut anonymous = record(&ada, ThreadId::generate(), 4);
    anonymous.from = None;
    fixture::put(&store, &[from_bob, to_bob, from_dave, anonymous]).await;

    let mut read = store.read().await.unwrap();
    let mut senders = senders(&mut read).await.unwrap();
    senders.sort_by(|a, b| a.email.cmp(&b.email));
    let shown: Vec<_> = senders
        .iter()
        .map(|s| {
            (
                s.email.as_str(),
                s.name.as_deref(),
                s.threads,
                s.last,
                s.replied,
            )
        })
        .collect();
    assert_eq!(
        shown,
        vec![
            ("ada@example.test", None, 1, at(2_000), false),
            ("bob@example.test", Some("Bob B"), 1, at(1_000), true),
            ("dave@example.test", None, 1, at(3_000), false),
        ]
    );
}

#[tokio::test]
async fn what_was_heard_leaves_out_spam_and_trash_and_is_read_from_its_index() {
    let (_dir, store, ada) = account().await;
    let records: Vec<_> = [
        (1, "Shop", MailboxRole::Inbox),
        (2, "Shop", MailboxRole::Archive),
        (3, "Shop Offers", MailboxRole::Inbox),
        (4, "Shop", MailboxRole::Spam),
        (5, "Shop", MailboxRole::Trash),
    ]
    .into_iter()
    .map(|(n, name, role)| {
        let mut message = record(&ada, ThreadId::generate(), n);
        message.from = Some(Address::named(name, "news@shop.test".parse().unwrap()));
        message.role = role;
        message
    })
    .collect();
    fixture::put(&store, &records).await;

    let mut read = store.read().await.unwrap();
    let heard: Vec<_> = heard(&mut read)
        .await
        .unwrap()
        .into_iter()
        .map(|h| (h.address, h.name, h.messages, h.first, h.last))
        .collect();
    let shop = |name: &str| ("news@shop.test".to_owned(), Some(name.to_owned()));
    let ((address, name), (other_address, other_name)) = (shop("Shop"), shop("Shop Offers"));
    assert_eq!(
        heard,
        vec![
            (address, name, 2, at(1_000), at(2_000)),
            (other_address, other_name, 1, at(3_000), at(3_000)),
        ]
    );

    let steps = plan(&store, include_str!("../../sql/message/heard.sql")).await;
    assert!(
        steps
            .iter()
            .any(|step| step.contains("COVERING INDEX message_heard")),
        "{steps:?}"
    );
    assert!(
        !steps.iter().any(|step| step.contains("TEMP B-TREE")),
        "{steps:?}"
    );
}

#[tokio::test]
async fn mail_that_comes_later_is_heard_when_it_came_whatever_date_it_gives() {
    let (_dir, store, ada) = account().await;
    let day = 24 * 60 * 60 * 1_000;
    let from = |n: u32, address: &str| {
        let mut message = record(&ada, ThreadId::generate(), n);
        message.from = Some(Address::named("Shop", address.parse().unwrap()));
        message
    };
    committed!(store, w => {
        // `record` dates the nth a second later than the one before.
        for (n, address, stored) in [
            (1, "a@first-week.test", day),
            (5, "a@first-week.test", day),
            (2, "a@later.test", 40 * day),
            (9_000, "a@later.test", 41 * day),
        ] {
            put(&mut w, &from(n, address), at(stored)).await.unwrap();
        }
    });
    let mut read = store.read().await.unwrap();
    let spans: Vec<_> = heard(&mut read)
        .await
        .unwrap()
        .into_iter()
        .map(|h| (h.address, h.first, h.last))
        .collect();
    assert_eq!(
        spans,
        [
            ("a@first-week.test".to_owned(), at(1_000), at(5_000)),
            ("a@later.test".to_owned(), at(40 * day), at(41 * day)),
        ]
    );
}

#[tokio::test]
async fn an_ingest_is_written_in_chunks_one_transaction_each_and_a_chunk_not_committed_is_not_there()
 {
    let (_dir, store, ada) = account().await;
    let threads: Vec<ThreadId> = (0..30).map(|_| ThreadId::generate()).collect();
    let records: Vec<_> = (0..450u32)
        .map(|n| {
            let mut m = record(&ada, threads[(n % 30) as usize], n);
            m.read = if n % 2 == 0 {
                ReadState::Read
            } else {
                ReadState::Unread
            };
            m
        })
        .collect();

    let mut commits = 0;
    for chunk in records.chunks(mail_logic::ingest::CHUNK) {
        let (puts, topics) = committed!(store, w => put_all(&mut w, chunk, at(9)).await.unwrap());
        assert!(puts.iter().all(|put| matches!(put, Put::Inserted(_))));
        assert!(!topics.threads.is_empty());
        commits += 1;
    }
    assert_eq!(commits, 3);
    // A last chunk that is dropped leaves nothing.
    let mut dropped = record(&ada, ThreadId::generate(), 1_000);
    dropped.id = MessageId::generate();
    let mut write = store.write().await.unwrap();
    put(&mut write, &dropped, at(9)).await.unwrap();
    drop(write);

    assert_eq!(count(&store, "message").await, 450);
    assert_eq!(count(&store, "thread").await, 30);
    let mut read = store.read().await.unwrap();
    for (at, thread) in threads.iter().enumerate() {
        let row = thread::get(&mut read, *thread).await.unwrap().unwrap();
        assert_eq!(row.message_count, 15);
        assert_eq!(row.unread_count, if at % 2 == 0 { 0 } else { 15 });
        assert_eq!(row.last_date, crate::fixture::at(1_000 * (420 + at as i64)));
    }
}

#[tokio::test]
async fn the_words_and_keys_these_tables_hold_read_back_what_was_written() {
    fn round_trips<T: Word + std::fmt::Debug>(all: &[T]) {
        for value in all {
            assert_eq!(T::from_word(value.word()), Ok(*value));
        }
        assert!(T::from_word("no such word").is_err());
    }
    round_trips(&[ReceiptAnswer::Sent, ReceiptAnswer::Declined]);
    round_trips(&[
        Attendance::Accepted,
        Attendance::Declined,
        Attendance::Tentative,
    ]);
    round_trips(&[
        AddressKind::To,
        AddressKind::Cc,
        AddressKind::Bcc,
        AddressKind::ReplyTo,
    ]);
    let schema = include_str!("../../migrations/0001_baseline.sql");
    for word in [
        "sent",
        "declined",
        "accepted",
        "tentative",
        "reply_to",
        "cc",
        "bcc",
    ] {
        assert!(schema.contains(&format!("'{word}'")), "{word}");
    }

    for key in [
        MessageKey::Rfc(rfc("a@example.test")),
        MessageKey::Gmail(0),
        MessageKey::Gmail(u64::MAX),
        MessageKey::Synthetic([9; 32]),
    ] {
        let (rfc, gmail, synthetic) = codec::key_columns(&key);
        assert_eq!(codec::key_from(rfc, gmail, synthetic), Ok(key));
    }
    assert!(codec::key_from(None, None, None).is_err());
    assert!(codec::key_from(Some("a@b".to_owned()), Some(1), None).is_err());
    assert!(codec::hash_from(&[0; 31]).is_err());
}

#[tokio::test]
async fn the_hot_message_reads_use_an_index() {
    let (_dir, store, ada) = account().await;
    fixture::put(&store, &[record(&ada, ThreadId::generate(), 1)]).await;
    for (name, sql, search) in [
        (
            "by rfc key",
            include_str!("../../sql/message/by_key_rfc.sql"),
            "message_key_rfc",
        ),
        (
            "by gmail key",
            include_str!("../../sql/message/by_key_gmail.sql"),
            "message_key_gmail",
        ),
        (
            "by digest key",
            include_str!("../../sql/message/by_key_synthetic.sql"),
            "message_key_syn",
        ),
        (
            "by Message-ID",
            include_str!("../../sql/message/by_rfc_id.sql"),
            "message_rfc_id",
        ),
        (
            "opening a thread",
            include_str!("../../sql/message/of_thread.sql"),
            "message_thread",
        ),
        (
            "its addresses",
            include_str!("../../sql/message/addresses_in_thread.sql"),
            "message_thread",
        ),
        (
            "its references",
            include_str!("../../sql/message/refs_in_thread.sql"),
            "message_thread",
        ),
        (
            "its labels",
            include_str!("../../sql/message/labels_in_thread.sql"),
            "message_thread",
        ),
        (
            "its parts",
            include_str!("../../sql/message/attachments_in_thread.sql"),
            "message_thread",
        ),
        (
            "the unfetched",
            include_str!("../../sql/message/unfetched.sql"),
            "",
        ),
        (
            "the binned",
            include_str!("../../sql/message/binned.sql"),
            "message_binned",
        ),
        (
            "the newest of a thread",
            include_str!("../../sql/thread/newest_facts.sql"),
            "message_thread",
        ),
        (
            "a thread's aggregates",
            include_str!("../../sql/thread/refresh.sql"),
            "message_thread",
        ),
        (
            "a thread's roles",
            include_str!("../../sql/thread/roles_add.sql"),
            "message_thread",
        ),
        (
            "a thread's labels",
            include_str!("../../sql/thread/labels_add.sql"),
            "message_thread",
        ),
        (
            "a thread by its server id",
            include_str!("../../sql/message/thread_by_provider.sql"),
            "",
        ),
    ] {
        let steps = plan(&store, sql).await;
        assert_no_table_scan(&steps);
        assert!(
            steps.iter().any(|step| step.contains(search)),
            "{name} does not use {search}: {steps:#?}"
        );
    }
    let steps = plan(
        &store,
        "SELECT r.rfc_id, m.thread FROM message_ref r JOIN message m ON m.id = r.message \
         WHERE r.rfc_id IN ('a', 'b')",
    )
    .await;
    assert!(
        steps.iter().any(|step| step.contains("message_ref_rfc")),
        "{steps:#?}"
    );
}

/// Every row of `table`, one line each, in an order that does not depend on how they were written.
async fn rows_of(store: &Store, table: &str) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    let columns: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT name FROM pragma_table_info('{table}')"
    )))
    .fetch_all(read.connection())
    .await
    .unwrap();
    let line = columns
        .iter()
        .map(|column| format!("quote(\"{column}\")"))
        .collect::<Vec<_>>()
        .join(" || '|' || ");
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT {line} AS line FROM {table} ORDER BY line"
    )))
    .fetch_all(read.connection())
    .await
    .unwrap()
}

/// The labels on each message, by the label's name, which is what stands for it in two stores.
async fn label_rows(store: &Store) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar(
        "SELECT hex(message) || '|' || (SELECT name FROM label WHERE label.id = message_label.label) \
         AS line FROM message_label ORDER BY line",
    )
    .fetch_all(read.connection())
    .await
    .unwrap()
}

/// The messages the full-text index finds for `word`.
async fn hits(store: &Store, word: &str) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar(
        "SELECT hex(m.id) AS line FROM message_fts JOIN message m ON m.rowid = message_fts.rowid \
         WHERE message_fts MATCH ? ORDER BY line",
    )
    .bind(word)
    .fetch_all(read.connection())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_chunk_mixing_new_held_and_filled_records_writes_what_putting_them_one_at_a_time_writes()
{
    async fn with_label() -> (tempfile::TempDir, Store, AccountId, mail_domain::LabelId) {
        let (dir, store, ada) = account().await;
        let receipts = label(&store, &ada, "Receipts").await;
        (dir, store, ada, receipts)
    }
    let (_dir_a, chunked, ada, chunked_label) = &with_label().await;
    let (_dir_b, single, _, single_label) = &with_label().await;

    let held = {
        let mut m = record(ada, ThreadId::generate(), 1);
        m.body = Body::Whole {
            raw: hash(1),
            text: Some("already here".to_owned()),
        };
        m
    };
    let headers = record(ada, ThreadId::generate(), 2);
    let shared = ThreadId::generate();
    let mut first = record(ada, shared, 3);
    first.reply_to = vec![person("list@example.test")];
    first.to = vec![
        person("bob@example.test"),
        Address::named("Carol", "carol@example.test".parse().unwrap()),
    ];
    first.cc = vec![person("dave@example.test")];
    first.bcc = vec![person("erin@example.test")];
    first.references = vec![rfc("root@example.test"), rfc("mid@example.test")];
    first.in_reply_to = Some(rfc("mid@example.test"));
    first.labels = vec![*chunked_label];
    first.body = Body::Whole {
        raw: hash(1),
        text: Some("quarterly widgets, \u{e9}t\u{e9}".to_owned()),
    };
    first.parts = vec![
        part("invoice.pdf", 100, Content::Held(hash(2))),
        Part {
            name: None,
            mime: "image/png".to_owned(),
            size: 10,
            inline: Inline::Embedded {
                cid: ContentId::parse("logo@example.test").unwrap(),
            },
            content: Content::InRaw(1),
        },
        part("big.zip", 1_000, Content::Remote("2".parse().unwrap())),
    ];
    let mut second = record(ada, shared, 4);
    second.key = MessageKey::Gmail(u64::MAX - 6);
    let mut third = record(ada, ThreadId::generate(), 5);
    third.key = MessageKey::Synthetic([9; 32]);
    third.from = None;
    third.role = MailboxRole::Trash;
    third.labels = vec![*chunked_label, *chunked_label];
    third.body = Body::Whole {
        raw: hash(1),
        text: None,
    };
    let mut again = held.clone();
    again.id = MessageId::generate();
    again.role = MailboxRole::Archive;
    let mut filling = headers.clone();
    filling.id = MessageId::generate();
    filling.body = Body::Whole {
        raw: hash(1),
        text: Some("zebra carol".to_owned()),
    };
    filling.parts = vec![part("filled.txt", 40, Content::Held(hash(3)))];
    let mut repeated = first.clone();
    repeated.id = MessageId::generate();

    let chunk = vec![
        first,
        again,
        second,
        filling,
        repeated,
        third,
        record(ada, ThreadId::generate(), 6),
    ];
    let relabelled = |label| {
        chunk
            .iter()
            .cloned()
            .map(|mut record| {
                record.labels.iter_mut().for_each(|on| *on = label);
                record
            })
            .collect::<Vec<_>>()
    };
    let for_single = relabelled(*single_label);

    for (store, held, headers) in [(chunked, &held, &headers), (single, &held, &headers)] {
        let held = held.clone();
        let headers = headers.clone();
        committed!(store, w => {
            for hash in [hash(1), hash(2), hash(3)] {
                blob(&mut w, hash).await;
            }
            put_all(&mut w, &[held, headers], at(5)).await.unwrap()
        });
    }

    let (chunk_puts, _) = committed!(chunked, w => put_all(&mut w, &chunk, at(9)).await.unwrap());
    // One transaction a record, each awaited in turn, which an iterator chain cannot do.
    let mut single_puts = Vec::with_capacity(for_single.len());
    for record in &for_single {
        let (put_one, _) = committed!(single, w => put(&mut w, record, at(9)).await.unwrap());
        single_puts.push(put_one);
    }
    assert_eq!(chunk_puts, single_puts);
    assert!(matches!(chunk_puts[0], Put::Inserted(_)));
    assert!(matches!(chunk_puts[1], Put::Held(_)));
    assert!(matches!(chunk_puts[3], Put::Filled(_)));
    assert_eq!(chunk_puts[4], Put::Held(chunk[0].id));

    for table in [
        "message",
        "message_address",
        "message_ref",
        "attachment",
        "thread",
    ] {
        let wrote = rows_of(chunked, table).await;
        assert!(!wrote.is_empty(), "{table} holds rows");
        assert_eq!(wrote, rows_of(single, table).await, "{table}");
    }
    assert_eq!(label_rows(chunked).await, label_rows(single).await);
    assert!(!label_rows(chunked).await.is_empty());
    for word in [
        "quarterly",
        "widgets",
        "carol",
        "zebra",
        "invoice",
        "bob",
        "here",
    ] {
        let found = hits(chunked, word).await;
        assert!(!found.is_empty(), "{word} is found");
        assert_eq!(found, hits(single, word).await, "{word}");
    }
    let mut read = chunked.read().await.unwrap();
    let stored = get(&mut read, chunk[0].id).await.unwrap().unwrap();
    assert_eq!(
        stored.size,
        "quarterly widgets, \u{e9}t\u{e9}".len() as u64 + 1_110
    );
}

// ---- lists of messages

/// Thirteen messages in five threads with dates that tie across threads, subjects and senders
/// that repeat (a few have no sender), and sizes that tie.
async fn mail(store: &Store, ada: &AccountId) -> Vec<Record> {
    let threads: Vec<ThreadId> = (0..5).map(|_| ThreadId::generate()).collect();
    let records: Vec<Record> = (0..13_u32)
        .map(|i| {
            let mut m = record(ada, threads[(i % 5) as usize], i);
            m.date = at(1_000 * i64::from(i % 6));
            m.subject = ["Apple", "Re: apple", "Banana"][(i % 3) as usize].to_owned();
            m.from = (i % 4 != 3).then(|| person(&format!("sender{}@example.test", i % 3)));
            m.body = Body::Whole {
                raw: hash(1),
                text: Some("z".repeat(10 * (i % 5) as usize)),
            };
            m
        })
        .collect();
    fixture::put(store, &records).await;
    records
}

fn everywhere() -> thread::Scope {
    thread::Scope {
        account: None,
        place: thread::Place::Everywhere,
    }
}

fn first(limit: u32) -> mail_domain::PageReq {
    mail_domain::PageReq { after: None, limit }
}

/// Every row of a list, a page at a time.
async fn listed_through(
    store: &Store,
    filter: &mail_domain::Filter,
    scope: &thread::Scope,
    order: MessageOrder,
    dir: mail_domain::SortDir,
    limit: u32,
) -> Vec<MessageRow> {
    let mut seen = Vec::new();
    let mut request = first(limit);
    loop {
        let mut read = store.read().await.unwrap();
        let listed = page(&mut read, filter, scope, at(0), order, dir, &request)
            .await
            .unwrap();
        assert!(listed.items.len() <= limit as usize);
        seen.extend(listed.items);
        match listed.next {
            Some(next) => request.after = Some(next),
            None => return seen,
        }
    }
}

#[tokio::test]
async fn a_list_has_a_row_for_each_message_in_every_order_and_direction() {
    use mail_domain::SortDir;
    let (_dir, store, ada) = account().await;
    let records = mail(&store, &ada).await;
    let mut every: Vec<MessageId> = records.iter().map(|record| record.id).collect();
    every.sort_by_key(|id| *id.as_uuid());
    for order in [
        MessageOrder::Date,
        MessageOrder::Subject,
        MessageOrder::Sender,
        MessageOrder::Size,
    ] {
        for dir in [SortDir::Asc, SortDir::Desc] {
            let seen = listed_through(
                &store,
                &mail_domain::Filter::All,
                &thread::Scope::account(&ada),
                order,
                dir,
                4,
            )
            .await;
            let mut ids: Vec<MessageId> = seen.iter().map(|row| row.message.record.id).collect();
            ids.sort_by_key(|id| *id.as_uuid());
            assert_eq!(ids, every, "{order:?} {dir:?}: each message once");
            for row in &seen {
                // Each row is the message as it is held, with the thread it is in.
                let held = get(&mut store.read().await.unwrap(), row.message.record.id)
                    .await
                    .unwrap();
                assert_eq!(Some(&row.message), held.as_ref());
                assert_eq!(row.thread.id, row.message.record.thread);
            }
            // The order is the one asked, with the date and then the id breaking ties.
            let key = |row: &MessageRow| {
                let stored = &row.message;
                let lead = match order {
                    MessageOrder::Date => String::new(),
                    MessageOrder::Subject => stored.record.subject.clone(),
                    MessageOrder::Sender => stored
                        .record
                        .from
                        .as_ref()
                        .map_or_else(String::new, |from| from.email.as_str().to_owned()),
                    MessageOrder::Size => format!("{:020}", stored.size),
                };
                (
                    lead,
                    stored.record.date,
                    stored.record.id.as_uuid().to_owned(),
                )
            };
            for pair in seen.windows(2) {
                let (before, after) = (key(&pair[0]), key(&pair[1]));
                match dir {
                    SortDir::Asc => assert!(before < after, "{order:?} {dir:?}"),
                    SortDir::Desc => assert!(before > after, "{order:?} {dir:?}"),
                }
            }
        }
    }
}

#[tokio::test]
async fn a_page_says_where_it_ends_and_the_next_begins_after_it() {
    use mail_domain::SortDir;
    let (_dir, store, ada) = account().await;
    mail(&store, &ada).await;
    let mut read = store.read().await.unwrap();
    let filter = mail_domain::Filter::All;
    let scope = thread::Scope::account(&ada);
    let one = page(
        &mut read,
        &filter,
        &scope,
        at(0),
        MessageOrder::Date,
        SortDir::Desc,
        &first(5),
    )
    .await
    .unwrap();
    assert_eq!(one.items.len(), 5);
    assert_eq!(one.next, one.items.last().map(|row| row.at.clone()));
    let all = page(
        &mut read,
        &filter,
        &scope,
        at(0),
        MessageOrder::Date,
        SortDir::Desc,
        &first(13),
    )
    .await
    .unwrap();
    assert_eq!(
        (all.items.len(), all.next),
        (13, None),
        "a page that holds the rest is the last"
    );
    let bad = page(
        &mut read,
        &filter,
        &scope,
        at(0),
        MessageOrder::Subject,
        SortDir::Desc,
        &mail_domain::PageReq {
            after: Some(mail_domain::Cursor("not a cursor".to_owned())),
            limit: 3,
        },
    )
    .await;
    assert!(matches!(bad, Err(StoreError::Unreadable { .. })), "{bad:?}");
}

#[tokio::test]
async fn a_message_is_listed_when_its_thread_is_in_scope_and_satisfies_the_filter() {
    use mail_domain::{Filter, SortDir};
    let (_dir, store, ada) = account().await;
    let bob = id("bob");
    fixture::add(&store, &bob, "bob@example.test").await;
    let (busy, quiet, theirs) = (
        ThreadId::generate(),
        ThreadId::generate(),
        ThreadId::generate(),
    );
    let mut seen_already = record(&ada, busy, 1);
    seen_already.read = ReadState::Read;
    let waiting = record(&ada, busy, 2);
    let mut sent = record(&ada, busy, 3);
    sent.role = MailboxRole::Sent;
    sent.read = ReadState::Read;
    let mut read_all = record(&ada, quiet, 4);
    read_all.read = ReadState::Read;
    let bobs = record(&bob, theirs, 5);
    fixture::put(
        &store,
        &[
            seen_already.clone(),
            waiting.clone(),
            sent.clone(),
            read_all.clone(),
            bobs.clone(),
        ],
    )
    .await;

    let ids = |rows: Vec<MessageRow>| {
        let mut ids: Vec<MessageId> = rows.into_iter().map(|row| row.message.record.id).collect();
        ids.sort_by_key(|id| *id.as_uuid());
        ids
    };
    let sorted = |mut messages: Vec<&Record>| {
        messages.sort_by_key(|record| *record.id.as_uuid());
        messages
            .into_iter()
            .map(|record| record.id)
            .collect::<Vec<_>>()
    };
    let list = |filter: Filter, scope: thread::Scope| {
        let store = &store;
        async move {
            ids(listed_through(
                store,
                &filter,
                &scope,
                MessageOrder::Date,
                SortDir::Desc,
                10,
            )
            .await)
        }
    };
    // The unread thread is listed whole, the message that was read among them.
    assert_eq!(
        list(
            Filter::Read(ReadState::Unread),
            thread::Scope::account(&ada)
        )
        .await,
        sorted(vec![&seen_already, &waiting, &sent])
    );
    assert_eq!(
        list(Filter::All, thread::Scope::account(&ada)).await,
        sorted(vec![&seen_already, &waiting, &sent, &read_all])
    );
    // So is a thread that has a message in the place.
    assert_eq!(
        list(Filter::All, thread::Scope::role(&ada, MailboxRole::Sent)).await,
        sorted(vec![&seen_already, &waiting, &sent])
    );
    assert_eq!(
        list(Filter::All, everywhere()).await,
        sorted(vec![&seen_already, &waiting, &sent, &read_all, &bobs])
    );
    assert!(list(Filter::Nothing, everywhere()).await.is_empty());
    assert_eq!(
        list(
            Filter::And(vec![
                Filter::Account(bob.clone()),
                Filter::Read(ReadState::Unread)
            ]),
            everywhere()
        )
        .await,
        [bobs.id]
    );
}

/// How the engine runs a statement built by a list, one line a step.
async fn plan_of(store: &Store, mut builder: sqlx::QueryBuilder<sqlx::Sqlite>) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    builder
        .build()
        .fetch_all(read.connection())
        .await
        .unwrap()
        .iter()
        .map(|row| row.try_get::<String, _>("detail").unwrap())
        .collect()
}

#[tokio::test]
async fn a_list_of_messages_is_read_through_indexes_in_every_order_and_place() {
    use mail_domain::{Cursor, Filter, SortDir};
    let (_dir, store, ada) = account().await;
    let travel = label(&store, &ada, "Travel").await;
    mail(&store, &ada).await;
    let after = Cursor(format!(
        "1000{}{}",
        '\u{1f}',
        MessageId::generate().as_uuid().simple()
    ));
    for scope in [
        thread::Scope::account(&ada),
        thread::Scope::role(&ada, MailboxRole::Inbox),
        thread::Scope::label(&ada, travel),
        everywhere(),
    ] {
        for order in [
            MessageOrder::Date,
            MessageOrder::Subject,
            MessageOrder::Sender,
            MessageOrder::Size,
        ] {
            for dir in [SortDir::Asc, SortDir::Desc] {
                for filter in [Filter::All, Filter::Read(ReadState::Unread)] {
                    // Only a list in date order has a cursor of two values.
                    let page = mail_domain::PageReq {
                        after: (order == MessageOrder::Date).then(|| after.clone()),
                        limit: 50,
                    };
                    for few in [false, true] {
                        let builder = super::list::page_builder(
                            &filter,
                            &scope,
                            at(0),
                            order,
                            dir,
                            &page,
                            few,
                            "EXPLAIN QUERY PLAN ",
                        )
                        .unwrap();
                        let steps = plan_of(&store, builder).await;
                        assert_no_table_scan(&steps);
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn messages_are_read_many_at_a_time_as_they_are_one_at_a_time() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut full = record(&ada, thread, 1);
    full.to = vec![person("bob@example.test"), person("carol@example.test")];
    full.cc = vec![person("dan@example.test")];
    full.bcc = vec![person("eve@example.test")];
    full.reply_to = vec![person("list@example.test")];
    full.references = vec![rfc("a@example.test"), rfc("b@example.test")];
    full.labels = vec![
        label(&store, &ada, "Travel").await,
        label(&store, &ada, "Work").await,
    ];
    full.labels.sort();
    full.body = Body::Whole {
        raw: hash(1),
        text: Some("hello".to_owned()),
    };
    full.parts = vec![
        part("a.pdf", 10, Content::Held(hash(2))),
        part("b.zip", 20, Content::Remote("2".parse().unwrap())),
    ];
    let plain = record(&ada, thread, 2);
    let elsewhere = record(&ada, ThreadId::generate(), 3);
    fixture::put(&store, &[full.clone(), plain.clone(), elsewhere.clone()]).await;

    let mut read = store.read().await.unwrap();
    // In the order asked, a missing id left out, one named twice read once.
    let asked = [
        elsewhere.id,
        MessageId::generate(),
        full.id,
        plain.id,
        full.id,
    ];
    let many = get_many(&mut read, &asked).await.unwrap();
    assert_eq!(
        many.iter()
            .map(|stored| stored.record.id)
            .collect::<Vec<_>>(),
        [elsewhere.id, full.id, plain.id]
    );
    for stored in &many {
        assert_eq!(
            Some(stored),
            get(&mut read, stored.record.id).await.unwrap().as_ref()
        );
    }
    assert_eq!(many[1].record.references.len(), 2);
    assert_eq!(many[1].record.bcc.len(), 1);
    assert_eq!(many[1].record.parts.len(), 2);
    assert!(get_many(&mut read, &[]).await.unwrap().is_empty());
}

#[tokio::test]
async fn the_ids_of_a_thread_are_its_messages_oldest_first_without_reading_them() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut late = record(&ada, thread, 1);
    late.date = at(9_000);
    let mut early = record(&ada, thread, 2);
    early.date = at(1_000);
    let mut tied_a = record(&ada, thread, 3);
    tied_a.date = at(5_000);
    let mut tied_b = record(&ada, thread, 4);
    tied_b.date = at(5_000);
    let other = record(&ada, ThreadId::generate(), 5);
    fixture::put(
        &store,
        &[
            late.clone(),
            early.clone(),
            tied_a.clone(),
            tied_b.clone(),
            other,
        ],
    )
    .await;
    let mut middle = vec![tied_a.id, tied_b.id];
    middle.sort_by_key(|id| *id.as_uuid());

    let mut read = store.read().await.unwrap();
    let ids = ids_of_thread(&mut read, thread).await.unwrap();
    assert_eq!(ids, [vec![early.id], middle, vec![late.id]].concat());
    assert_eq!(
        ids,
        of_thread(&mut read, thread)
            .await
            .unwrap()
            .iter()
            .map(|stored| stored.record.id)
            .collect::<Vec<_>>()
    );
    assert!(
        ids_of_thread(&mut read, ThreadId::generate())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn the_parts_still_on_the_server_are_listed_for_the_mailbox_that_holds_their_messages() {
    use mail_domain::{MailboxRef, RemoteRef, Section};
    let (_dir, store, ada) = account().await;
    fixture::folders(&store, &ada, &["INBOX", "Archive"]).await;
    let thread = ThreadId::generate();
    let mut two = record(&ada, thread, 1);
    two.parts = vec![
        part("a.zip", 300, Content::Remote("2".parse().unwrap())),
        part("here.txt", 5, Content::Held(hash(2))),
        part("b.zip", 400, Content::Remote("3".parse().unwrap())),
    ];
    let mut one = record(&ada, thread, 2);
    one.parts = vec![part("c.zip", 500, Content::Remote("2".parse().unwrap()))];
    let mut filed = record(&ada, thread, 3);
    filed.parts = vec![part("d.zip", 600, Content::Remote("2".parse().unwrap()))];
    let whole = record(&ada, thread, 4);
    fixture::put(
        &store,
        &[two.clone(), one.clone(), filed.clone(), whole.clone()],
    )
    .await;
    let at_inbox = |uid| RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid,
    };
    committed!(store, w => {
        crate::remote::put(&mut w, &ada, &at_inbox(1), two.id).await.unwrap();
        crate::remote::put(&mut w, &ada, &at_inbox(2), one.id).await.unwrap();
        crate::remote::put(&mut w, &ada, &at_inbox(4), whole.id).await.unwrap();
        crate::remote::put(
            &mut w,
            &ada,
            &RemoteRef::Imap { mailbox: "Archive".to_owned(), uidvalidity: 1, uid: 3 },
            filed.id,
        )
        .await
        .unwrap();
    });
    let inbox = MailboxRef {
        account: ada.clone(),
        path: "INBOX".to_owned(),
    };
    let part_of = |message: MessageId, section: &str, size: u64| RemotePart {
        message,
        section: section.parse::<Section>().unwrap(),
        size,
    };
    // Smallest first, whichever message holds it.
    let expected = vec![
        part_of(two.id, "2", 300),
        part_of(two.id, "3", 400),
        part_of(one.id, "2", 500),
    ];

    let mut read = store.read().await.unwrap();
    assert_eq!(
        remote_parts_in(&mut read, &inbox, 10).await.unwrap(),
        expected
    );
    assert_eq!(
        remote_parts_in(&mut read, &inbox, 2).await.unwrap(),
        expected[..2],
        "at most the limit"
    );
    assert!(
        remote_parts_in(&mut read, &inbox, 0)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        remote_parts_in(
            &mut read,
            &MailboxRef {
                path: "Archive".to_owned(),
                ..inbox.clone()
            },
            10
        )
        .await
        .unwrap(),
        [part_of(filed.id, "2", 600)]
    );
    assert!(
        remote_parts_in(
            &mut read,
            &MailboxRef {
                path: "Trash".to_owned(),
                ..inbox
            },
            10
        )
        .await
        .unwrap()
        .is_empty()
    );
}

#[tokio::test]
async fn a_rewritten_message_reads_back_with_its_new_headers_and_keeps_what_the_person_decided() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let receipts = label(&store, &ada, "Receipts").await;
    let mut held = record(&ada, thread, 1);
    held.read = ReadState::Read;
    held.star = Star::Starred;
    held.flag = mail_domain::Hue::Blue;
    held.role = MailboxRole::Archive;
    held.labels = vec![receipts];
    held.references = vec![rfc("old@example.test")];
    held.parts = vec![part("old.pdf", 100, Content::Remote("2".parse().unwrap()))];
    fixture::put(&store, std::slice::from_ref(&held)).await;
    committed!(store, w => hold_server_sizes(&mut w, &[(held.id, 50)]).await.unwrap());

    let mut new = record(&ada, ThreadId::generate(), 1);
    new.id = held.id;
    new.key = held.key.clone();
    new.subject = "Fresh heading".to_owned();
    new.from = Some(person("eve@example.test"));
    new.to = vec![person("fay@example.test")];
    new.cc = vec![person("gus@example.test")];
    new.references = vec![rfc("new@example.test")];
    new.in_reply_to = Some(rfc("new@example.test"));
    new.body = Body::Whole {
        raw: hash(1),
        text: Some("new text".to_owned()),
    };
    new.parts = vec![part("new.pdf", 400, Content::Held(hash(2)))];
    // What a rewrite leaves alone is not read from the record.
    new.read = ReadState::Unread;
    new.star = Star::Unstarred;
    new.role = MailboxRole::Trash;
    new.labels = Vec::new();
    committed!(store, w => {
        blob(&mut w, hash(1)).await;
        blob(&mut w, hash(2)).await;
        rewrite(&mut w, &new).await.unwrap();
    });

    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, held.id).await.unwrap().unwrap();
    let expected = Record {
        thread,
        read: ReadState::Read,
        star: Star::Starred,
        flag: mail_domain::Hue::Blue,
        marks: Default::default(),
        role: MailboxRole::Archive,
        labels: vec![receipts],
        ..new.clone()
    };
    assert_eq!(stored.record, expected);
    assert_eq!(stored.server_size, Some(50));
    assert_eq!(stored.size, "new text".len() as u64 + 400);
    drop(read);
    let row = thread_row(&store, thread).await;
    assert_eq!(row.subject, "Fresh heading");
    assert_eq!(row.from, new.from);
    assert_eq!(row.preview.as_deref(), Some("new text"));
    assert_eq!((row.starred_count, row.unread_count), (1, 0));
    assert_eq!(row.labels, vec![receipts]);
}

#[tokio::test]
async fn a_rewritten_message_is_found_by_its_new_subject_and_not_its_old() {
    let (_dir, store, ada) = account().await;
    let mut held = record(&ada, ThreadId::generate(), 1);
    held.subject = "zebra".to_owned();
    fixture::put(&store, std::slice::from_ref(&held)).await;
    assert_eq!(hits(&store, "zebra").await.len(), 1);

    held.subject = "giraffe".to_owned();
    committed!(store, w => rewrite(&mut w, &held).await.unwrap());
    assert_eq!(hits(&store, "giraffe").await.len(), 1);
    assert!(hits(&store, "zebra").await.is_empty());
}

#[tokio::test]
async fn rewriting_a_message_that_is_not_held_is_not_found() {
    let (_dir, store, ada) = account().await;
    let mut missing = record(&ada, ThreadId::generate(), 1);
    missing.id = MessageId::generate();
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        rewrite(&mut write, &missing).await,
        Err(StoreError::NotFound { what: "message" })
    ));
}
