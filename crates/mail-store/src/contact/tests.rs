use mail_domain::{Address, MailboxRole};
use mail_logic::contact::learn::SENT_KEPT;

use super::*;
use crate::fixture::{self, at, committed, id, open};
use crate::{Store, Touched};

const BASE: i64 = 1_700_000_000_000;
const DAY: i64 = 86_400_000;
const ME: &str = "me@example.test";

/// `day` days after a fixed Monday.
fn day(day: i64) -> Timestamp {
    at(BASE + day * DAY)
}

fn addr(name: Option<&str>, email: &str) -> Address {
    Address {
        name: name.map(str::to_owned),
        email: email.parse().unwrap(),
    }
}

/// A message `day` days in, in `mailbox`, from `from` to `to`, with nothing a list would say.
fn seen<'a>(
    mailbox: MailboxRole,
    day_n: i64,
    from: &'a Address,
    to: &'a [Address],
    subject: &'a str,
) -> Seen<'a> {
    Seen {
        mailbox,
        date: day(day_n),
        from,
        to,
        cc: &[],
        bcc: &[],
        subject,
        sender: Kind::Person,
    }
}

async fn ada() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, ME).await;
    (dir, store, ada)
}

async fn received(store: &Store, account: &AccountId, day_n: i64, from: Address) {
    let me = [addr(None, ME)];
    committed!(store, w => learn_seen(
        &mut w,
        account,
        &seen(MailboxRole::Inbox, day_n, &from, &me, "hello"),
    )
    .await
    .unwrap());
}

async fn sent(store: &Store, account: &AccountId, day_n: i64, to: &[Address], subject: &str) {
    let from = addr(Some("Me"), ME);
    committed!(store, w => learn_seen(
        &mut w,
        account,
        &seen(MailboxRole::Sent, day_n, &from, to, subject),
    )
    .await
    .unwrap());
}

async fn offered(store: &Store, typed: &str) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    suggest(&mut read, typed, 10)
        .await
        .unwrap()
        .into_iter()
        .map(|contact| contact.address)
        .collect()
}

#[tokio::test]
async fn a_dismissed_address_is_not_suggested_until_it_is_written_to_again() {
    let (_dir, store, ada) = ada().await;
    let typo = [addr(None, "grcae@example.test")];
    sent(&store, &ada, 0, &typo, "one").await;
    assert_eq!(offered(&store, "grc").await, ["grcae@example.test"]);

    committed!(store, w => assert!(
        dismiss(&mut w, "grcae@example.test", day(1)).await.unwrap()
    ));
    assert!(offered(&store, "grc").await.is_empty());
    // Hearing from it is not writing to it, and nor is mail sent before it was dismissed,
    // synced afterwards.
    received(&store, &ada, 2, addr(None, "grcae@example.test")).await;
    sent(&store, &ada, 0, &typo, "an old one").await;
    assert!(offered(&store, "grc").await.is_empty());
    assert!(
        contact(&store, "grcae@example.test").await.is_some(),
        "the entry stays"
    );

    sent(&store, &ada, 3, &typo, "again").await;
    assert_eq!(offered(&store, "grc").await, ["grcae@example.test"]);
}

async fn contact(store: &Store, address: &str) -> Option<Contact> {
    let mut read = store.read().await.unwrap();
    get(&mut read, address).await.unwrap()
}

/// A stored message of `account` in `mailbox`, with the thread it needs.
async fn stored_message(write: &mut Write, account: &AccountId, n: u128, role: &str) -> MessageId {
    let thread = codec::id_blob(&uuid::Uuid::from_u128(n + 1_000_000));
    let message = MessageId::from_uuid(uuid::Uuid::from_u128(n));
    sqlx::query(
        "INSERT INTO thread (id, account, message_count, unread_count, starred_count, \
         attached_count, last_date, newest, oldest, subject, sort_subject, sort_sender, size) \
         VALUES (?, ?, 1, 0, 0, 0, 0, ?, ?, '', '', '', 0)",
    )
    .bind(&thread)
    .bind(account.as_str())
    .bind(codec::id_blob(message.as_uuid()))
    .bind(codec::id_blob(message.as_uuid()))
    .execute(write.connection())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO message (id, account, thread, key_rfc, date, subject, read, starred, role, \
         size, stored_at) VALUES (?, ?, ?, ?, 0, '', 1, 0, ?, 0, 0)",
    )
    .bind(codec::id_blob(message.as_uuid()))
    .bind(account.as_str())
    .bind(&thread)
    .bind(format!("m{n}@example.test"))
    .bind(role)
    .execute(write.connection())
    .await
    .unwrap();
    message
}

async fn card_id_of(store: &Store, address: &str) -> Option<CardId> {
    let mut read = store.read().await.unwrap();
    card_of(&mut read, address)
        .await
        .unwrap()
        .map(|card| card.id)
}

async fn count(store: &Store, sql: &'static str) -> i64 {
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar(sql)
        .fetch_one(read.connection())
        .await
        .unwrap()
}

// ------------------------------------------------------------------ learning

#[tokio::test]
async fn received_and_sent_mail_teach_the_book() {
    let (_dir, store, ada) = ada().await;
    received(
        &store,
        &ada,
        0,
        addr(Some("Ada Lovelace"), "Ada@Example.test"),
    )
    .await;
    received(&store, &ada, 3, addr(Some("Ada L."), "ada@example.test")).await;
    sent(
        &store,
        &ada,
        5,
        &[addr(Some("Bob"), "bob@example.test")],
        "hi",
    )
    .await;

    let ada_row = contact(&store, "ada@example.test").await.unwrap();
    assert_eq!(
        ada_row.name.as_deref(),
        Some("Ada L."),
        "the most recent name"
    );
    assert_eq!(ada_row.received.count, 2);
    assert_eq!(ada_row.received.last, Some(day(3)));
    assert_eq!(ada_row.written.count, 0);
    assert_eq!(ada_row.account, Some(ada));
    assert_eq!(ada_row.origin, Origin::History);
    let bob = contact(&store, "bob@example.test").await.unwrap();
    assert_eq!(bob.written.count, 1);
    assert_eq!(bob.written.last, Some(day(5)));
    assert_eq!(contact(&store, ME).await.unwrap().kind, Kind::Own);

    let mut read = store.read().await.unwrap();
    assert_eq!(list(&mut read).await.unwrap().len(), 3);
}

#[tokio::test]
async fn a_learning_write_says_the_contacts_changed_and_a_spam_one_says_nothing() {
    let (_dir, store, ada) = ada().await;
    let from = addr(None, "prince@example.test");
    let me = [addr(None, ME)];
    let ((), topics) = committed!(store, w => learn_seen(
        &mut w,
        &ada,
        &seen(MailboxRole::Inbox, 0, &from, &me, "hi"),
    )
    .await
    .unwrap());
    assert!(topics.areas.contains(Areas::CONTACTS));

    let ((), topics) = committed!(store, w => learn_seen(
        &mut w,
        &ada,
        &seen(MailboxRole::Spam, 0, &from, &me, "win"),
    )
    .await
    .unwrap());
    assert!(topics.is_empty());
}

#[tokio::test]
async fn a_message_is_counted_once_and_spam_and_drafts_not_at_all() {
    let (_dir, store, ada) = ada().await;
    let from = addr(Some("Ada"), "ada@example.test");
    let me = [addr(None, ME)];
    let (message, spam, draft) = {
        let mut w = store.write().await.unwrap();
        let message = stored_message(&mut w, &ada, 1, "inbox").await;
        let spam = stored_message(&mut w, &ada, 2, "spam").await;
        let draft = stored_message(&mut w, &ada, 3, "drafts").await;
        w.commit().await.unwrap();
        (message, spam, draft)
    };
    let (counted, _) = committed!(store, w => {
        let first = learn_message(&mut w, &ada, message, &seen(MailboxRole::Inbox, 0, &from, &me, "a"))
            .await
            .unwrap();
        // Fetched again, as a resurvey after a restart does.
        let again = learn_message(&mut w, &ada, message, &seen(MailboxRole::Inbox, 0, &from, &me, "a"))
            .await
            .unwrap();
        let spam = learn_message(&mut w, &ada, spam, &seen(MailboxRole::Spam, 0, &from, &me, "a"))
            .await
            .unwrap();
        let draft = learn_message(&mut w, &ada, draft, &seen(MailboxRole::Drafts, 0, &from, &me, "a"))
            .await
            .unwrap();
        // A message nobody stored cannot be marked, so it teaches nothing.
        let stranger = learn_message(
            &mut w,
            &ada,
            MessageId::generate(),
            &seen(MailboxRole::Inbox, 0, &from, &me, "a"),
        )
        .await
        .unwrap();
        (first, again, spam, draft, stranger)
    });
    assert_eq!(counted, (true, false, false, false, false));
    assert_eq!(
        contact(&store, "ada@example.test")
            .await
            .unwrap()
            .received
            .count,
        1
    );
    assert_eq!(
        count(
            &store,
            "SELECT count(*) FROM message WHERE contacts_counted = 1"
        )
        .await,
        1,
        "only the message that taught something is marked"
    );
}

#[tokio::test]
async fn someone_written_to_once_ranks_above_a_frequent_sender() {
    let (_dir, store, ada) = ada().await;
    for n in 0..5 {
        received(&store, &ada, n, addr(Some("Alerts"), "alerts@example.test")).await;
    }
    sent(
        &store,
        &ada,
        0,
        &[addr(Some("Alice"), "alice@example.test")],
        "hi",
    )
    .await;
    assert_eq!(
        offered(&store, "al").await,
        ["alice@example.test", "alerts@example.test"]
    );
}

#[tokio::test]
async fn a_no_reply_or_list_sender_is_offered_only_once_written_to() {
    let (_dir, store, ada) = ada().await;
    received(
        &store,
        &ada,
        0,
        addr(Some("Shop"), "no-reply@shop.example.test"),
    )
    .await;
    received(
        &store,
        &ada,
        0,
        addr(Some("Shop Help"), "help@shop.example.test"),
    )
    .await;
    let poster = addr(Some("Poster"), "poster@shop.example.test");
    let me = [addr(None, ME)];
    committed!(store, w => learn_seen(
        &mut w,
        &ada,
        &Seen {
            sender: learn::sender_kind(
                MailboxRole::Inbox,
                Some(b"List-Id: Talk <talk.example.test>\r\n\r\nhi"),
            ),
            ..seen(MailboxRole::Inbox, 0, &poster, &me, "hi")
        },
    )
    .await
    .unwrap());
    assert_eq!(
        contact(&store, "poster@shop.example.test")
            .await
            .unwrap()
            .kind,
        Kind::Bulk
    );
    assert_eq!(offered(&store, "shop").await, ["help@shop.example.test"]);

    sent(
        &store,
        &ada,
        1,
        &[addr(None, "no-reply@shop.example.test")],
        "q",
    )
    .await;
    let after = offered(&store, "shop").await;
    assert_eq!(after.len(), 2);
    assert_eq!(after[0], "no-reply@shop.example.test", "written to: first");
}

#[tokio::test]
async fn the_users_own_address_is_never_offered() {
    let (_dir, store, ada) = ada().await;
    sent(&store, &ada, 0, &[addr(None, "bob@example.test")], "hi").await;
    // A copy to themselves, arriving in the inbox.
    received(&store, &ada, 1, addr(Some("Me"), ME)).await;
    assert_eq!(offered(&store, "").await, ["bob@example.test"]);
}

#[tokio::test]
async fn a_confirmed_send_counts_its_recipients_once_even_when_its_sent_copy_arrives() {
    let (_dir, store, ada) = ada().await;
    let to = [addr(Some("Bob Typed"), "Bob@example.test")];
    let bcc = [addr(None, "hidden@example.test")];
    let rcpt = vec![
        "bob@example.test".to_owned(),
        "hidden@example.test".to_owned(),
    ];
    let ((), topics) = committed!(store, w => learn_submission(
        &mut w,
        &ada,
        Some(Submission { to: &to, cc: &[], bcc: &bcc, subject: "Plans" }),
        ME,
        &rcpt,
        day(4),
    )
    .await
    .unwrap());
    assert!(topics.areas.contains(Areas::CONTACTS));
    let after_send = contact(&store, "bob@example.test").await.unwrap();
    assert_eq!(after_send.written.count, 1);
    assert_eq!(after_send.name.as_deref(), Some("Bob Typed"));

    // The Sent copy, synced later: recognised, not counted again.
    sent(&store, &ada, 4, &to, "Plans").await;
    assert_eq!(
        contact(&store, "bob@example.test")
            .await
            .unwrap()
            .written
            .count,
        1
    );
    assert_eq!(contact(&store, ME).await.unwrap().kind, Kind::Own);
    // A second, different message to Bob does count.
    sent(&store, &ada, 6, &to, "More plans").await;
    assert_eq!(
        contact(&store, "bob@example.test")
            .await
            .unwrap()
            .written
            .count,
        2
    );
    assert_eq!(
        contact(&store, "hidden@example.test")
            .await
            .unwrap()
            .written
            .count,
        1,
        "Bcc is written to"
    );
    assert_eq!(count(&store, "SELECT count(*) FROM contact_sent").await, 0);
}

#[tokio::test]
async fn a_submission_whose_draft_is_gone_is_learned_from_its_envelope() {
    let (_dir, store, ada) = ada().await;
    let rcpt = vec!["carol@example.test".to_owned(), "not an address".to_owned()];
    committed!(store, w => learn_submission(&mut w, &ada, None, ME, &rcpt, day(1))
        .await
        .unwrap());
    let carol = contact(&store, "carol@example.test").await.unwrap();
    assert_eq!(carol.written.count, 1);
    assert_eq!(carol.name, None);
    assert_eq!(count(&store, "SELECT count(*) FROM contact_sent").await, 1);
}

#[tokio::test]
async fn only_the_newest_submissions_wait_for_their_sent_copy() {
    let (_dir, store, ada) = ada().await;
    let ((), _) = committed!(store, w => {
        for n in 0..SENT_KEPT + 5 {
            let rcpt = vec![format!("p{n}@example.test")];
            learn_submission(&mut w, &ada, None, ME, &rcpt, day(1)).await.unwrap();
        }
    });
    assert_eq!(
        count(&store, "SELECT count(*) FROM contact_sent").await,
        i64::try_from(SENT_KEPT).unwrap()
    );
    assert_eq!(
        count(
            &store,
            "SELECT count(*) FROM contact_sent WHERE fingerprint LIKE 'p0@%'"
        )
        .await,
        0,
        "the oldest was forgotten"
    );
}

// ------------------------------------------------------------------ hand edits

#[tokio::test]
async fn a_name_given_by_hand_survives_later_mail_and_can_be_given_back() {
    let (_dir, store, ada) = ada().await;
    received(
        &store,
        &ada,
        0,
        addr(Some("A. Lovelace"), "ada@example.test"),
    )
    .await;
    let (given, topics) = committed!(store, w => put(
        &mut w,
        "Ada@example.test",
        Some("Ada"),
        &Origin::Manual,
    )
    .await
    .unwrap());
    assert!(topics.areas.contains(Areas::CONTACTS));
    assert_eq!(given.name.as_deref(), Some("Ada"));
    assert_eq!(given.received.count, 1, "the counts are kept");

    received(&store, &ada, 1, addr(Some("Countess"), "ada@example.test")).await;
    let kept = contact(&store, "ada@example.test").await.unwrap();
    assert_eq!(kept.name.as_deref(), Some("Ada"));
    assert_eq!(kept.received.count, 2);

    committed!(store, w => put(&mut w, "ada@example.test", None, &Origin::History)
        .await
        .unwrap());
    received(&store, &ada, 2, addr(Some("Ada King"), "ada@example.test")).await;
    let returned = contact(&store, "ada@example.test").await.unwrap();
    assert_eq!(returned.name.as_deref(), Some("Ada King"));
    assert_eq!(returned.origin, Origin::History);
}

#[tokio::test]
async fn a_contact_added_by_hand_is_offered_renamed_in_its_keys_and_removed_with_them() {
    let (_dir, store, _ada) = ada().await;
    let (added, _) = committed!(store, w => put(
        &mut w,
        " Zed@Example.test ",
        Some("Zed"),
        &Origin::Book("carddav:https://dav.example.test/book/".to_owned()),
    )
    .await
    .unwrap());
    assert_eq!(added.address, "zed@example.test");
    assert_eq!(offered(&store, "zed").await, ["zed@example.test"]);
    assert_eq!(offered(&store, "zorro").await, Vec::<String>::new());
    assert_eq!(
        contact(&store, "zed@example.test").await.unwrap().origin,
        Origin::Book("carddav:https://dav.example.test/book/".to_owned())
    );

    committed!(store, w => put(&mut w, "zed@example.test", Some("Zorro"), &Origin::Manual)
        .await
        .unwrap());
    assert_eq!(offered(&store, "zorro").await, ["zed@example.test"]);
    let mut read = store.read().await.unwrap();
    let mut keys: Vec<String> = sqlx::query_scalar("SELECT key FROM contact_key ORDER BY key")
        .fetch_all(read.connection())
        .await
        .unwrap();
    drop(read);
    let mut expected = learn::key_words(&contact(&store, "zed@example.test").await.unwrap());
    keys.sort();
    expected.sort();
    assert_eq!(
        keys, expected,
        "the old name's keys went, the new one's came"
    );

    let (removed, topics) =
        committed!(store, w => remove(&mut w, "zed@example.test").await.unwrap());
    assert!(removed);
    assert!(topics.areas.contains(Areas::CONTACTS));
    let (again, topics) = committed!(store, w => remove(&mut w, "zed@example.test").await.unwrap());
    assert!(!again);
    assert!(topics.is_empty());
    assert_eq!(count(&store, "SELECT count(*) FROM contact_key").await, 0);
    let mut read = store.read().await.unwrap();
    assert_eq!(list(&mut read).await.unwrap(), vec![]);
}

#[tokio::test]
async fn something_that_is_not_an_address_is_refused_or_not_found() {
    let (_dir, store, _ada) = ada().await;
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        put(&mut write, "not an address", Some("X"), &Origin::Manual).await,
        Err(StoreError::Conflict { .. })
    ));
    assert!(!remove(&mut write, "nobody").await.unwrap());
    assert_eq!(get(&mut write, "nobody").await.unwrap(), None);
}

// ------------------------------------------------------------------ completion

#[tokio::test]
async fn a_prefix_finds_any_word_of_the_name_or_the_address() {
    const CASES: &[(&str, &[&str])] = &[
        ("ren", &["renee@example.test"]),
        ("RENÉE", &["renee@example.test"]),
        ("müller", &["renee@example.test"]),
        ("mul", &["renee@example.test"]),
        ("ren mul", &["renee@example.test"]),
        ("j.sm", &["j.smith@work.example.test"]),
        ("smith", &["j.smith@work.example.test"]),
        ("work.ex", &["j.smith@work.example.test"]),
        ("exam", &["renee@example.test"]),
        ("zzz", &[]),
    ];
    let (_dir, store, ada) = ada().await;
    received(
        &store,
        &ada,
        0,
        addr(Some("Renée Müller"), "renee@example.test"),
    )
    .await;
    received(
        &store,
        &ada,
        0,
        addr(Some("Jo"), "j.smith@work.example.test"),
    )
    .await;
    for (typed, expected) in CASES {
        assert_eq!(offered(&store, typed).await, *expected, "{typed:?}");
    }
}

#[tokio::test]
async fn completion_stops_at_k_and_reads_on_past_hidden_entries() {
    let (_dir, store, ada) = ada().await;
    // Newest first in the ranking: the bulk senders are the best-ranked and never offered, so the
    // first pages are all hidden.
    let ((), _) = committed!(store, w => {
        for n in 0..150 {
            let from = addr(None, &format!("p{n:03}@example.test"));
            let me = [addr(None, ME)];
            learn_seen(&mut w, &ada, &seen(MailboxRole::Inbox, n, &from, &me, "a")).await.unwrap();
        }
        for n in 0..100 {
            let from = addr(None, &format!("noreply@n{n:03}.example.test"));
            let me = [addr(None, ME)];
            learn_seen(&mut w, &ada, &seen(MailboxRole::Inbox, 1_000 + n, &from, &me, "a")).await.unwrap();
        }
    });
    let mut read = store.read().await.unwrap();
    let best = suggest(&mut read, "p", 3).await.unwrap();
    let addresses: Vec<_> = best.iter().map(|c| c.address.as_str()).collect();
    assert_eq!(
        addresses,
        [
            "p149@example.test",
            "p148@example.test",
            "p147@example.test"
        ]
    );
    assert_eq!(suggest(&mut read, "p", 0).await.unwrap(), vec![]);
    assert_eq!(suggest(&mut read, "p", 500).await.unwrap().len(), 150);
    // No prefix: everything offered, the hidden bulk senders still not among them.
    assert_eq!(suggest(&mut read, "", 500).await.unwrap().len(), 150);
    assert_eq!(suggest(&mut read, "noreply", 500).await.unwrap(), vec![]);
}

#[tokio::test]
async fn a_completion_is_a_range_scan_of_the_keys_not_a_scan_of_the_contacts() {
    let (_dir, store, _ada) = ada().await;
    let mut read = store.read().await.unwrap();
    let rows = sqlx::query(concat!(
        "EXPLAIN QUERY PLAN ",
        include_str!("../../sql/contact/suggest.sql")
    ))
    .bind("ren")
    .bind(prefix_end("ren"))
    .bind("ren")
    .bind(prefix_end("ren"))
    .bind(PAGE)
    .bind(0_i64)
    .fetch_all(read.connection())
    .await
    .unwrap();
    let plan: Vec<String> = rows
        .iter()
        .map(|row| row.try_get("detail").unwrap())
        .collect();
    let ranges = plan
        .iter()
        .filter(|step| {
            step.starts_with("SEARCH") && step.contains("contact_key") && step.contains("key>?")
        })
        .count();
    assert_eq!(
        ranges, 2,
        "one range of the keys for each way to match: {plan:#?}"
    );
    assert!(
        plan.iter()
            .any(|step| step.starts_with("SEARCH c USING INDEX") && step.contains("address=?")),
        "each key finds its contact by primary key: {plan:#?}"
    );
    assert!(
        !plan.iter().any(|step| step.starts_with("SCAN c")),
        "the contacts are not scanned: {plan:#?}"
    );
}

// ------------------------------------------------------------------ address books, cards, groups

fn book_at(url: &str, account: Option<&AccountId>) -> AddressBook {
    AddressBook {
        url: url.to_owned(),
        token: Some("sync-1".to_owned()),
        account: account.cloned(),
        login: Some("me".to_owned()),
        ..AddressBook::default()
    }
}

const BOOK: &str = "https://dav.example.test/book/";

fn local_card(uid: &str, name: &str, addresses: &[&str]) -> Card {
    Card {
        id: CardId::local(uid),
        name: name.to_owned(),
        addresses: addresses.iter().map(|a| (*a).to_owned()).collect(),
        vcard: format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:{name}\r\nEND:VCARD\r\n"),
        uid: Some(uid.to_owned()),
        etag: None,
        home: Home::Local,
    }
}

fn synced_card(href: &str, name: &str, addresses: &[&str]) -> Card {
    Card {
        id: CardId(href.to_owned()),
        uid: None,
        etag: Some("\"1\"".to_owned()),
        home: Home::Book {
            url: BOOK.to_owned(),
            href: href.to_owned(),
            edit: Edit::Synced,
        },
        ..local_card("unused", name, addresses)
    }
}

#[tokio::test]
async fn an_address_books_sync_state_is_kept_replaced_and_listed_by_url() {
    let (_dir, store, ada) = ada().await;
    let mut read = store.read().await.unwrap();
    assert_eq!(book(&mut read, BOOK).await.unwrap(), None);
    drop(read);
    let first = book_at(BOOK, Some(&ada));
    let (_, topics) = committed!(store, w => {
        put_book(&mut w, &first).await.unwrap();
        put_book(&mut w, &book_at("https://dav.example.test/another/", None)).await.unwrap();
    });
    assert!(topics.areas.contains(Areas::CONTACTS));
    let (_, _) = committed!(store, w => {
        put_book(&mut w, &AddressBook { token: Some("sync-2".to_owned()), ..first.clone() }).await.unwrap();
        set_book_token(&mut w, "https://dav.example.test/another/", None).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(
        book(&mut read, BOOK)
            .await
            .unwrap()
            .unwrap()
            .token
            .as_deref(),
        Some("sync-2")
    );
    let urls: Vec<_> = books(&mut read)
        .await
        .unwrap()
        .into_iter()
        .map(|b| (b.url, b.token))
        .collect();
    assert_eq!(
        urls,
        [
            ("https://dav.example.test/another/".to_owned(), None),
            (BOOK.to_owned(), Some("sync-2".to_owned()))
        ]
    );
    drop(read);

    let mut write = store.write().await.unwrap();
    assert!(matches!(
        set_book_token(&mut write, "https://nowhere.test/", None).await,
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        put_book(&mut write, &book_at("https://x.test/", Some(&id("nobody")))).await,
        Err(StoreError::Conflict { .. })
    ));
}

#[tokio::test]
async fn cards_are_kept_listed_found_by_address_replaced_and_forgotten() {
    let (_dir, store, _ada) = ada().await;
    committed!(store, w => put_book(&mut w, &book_at(BOOK, None)).await.unwrap());
    let ada_card = local_card(
        "ada-1",
        "ada Lovelace",
        &["ada@example.test", "countess@example.test"],
    );
    let bob = synced_card(
        "https://dav.example.test/book/bob.vcf",
        "Bob",
        &["bob@example.test", "ada@example.test"],
    );
    let nobody = local_card("zed", "Žofia", &[]);
    let ((), topics) = committed!(store, w => {
        for each in [&ada_card, &bob, &nobody] {
            put_card(&mut w, each).await.unwrap();
        }
    });
    assert!(topics.areas.contains(Areas::CONTACTS));

    let mut read = store.read().await.unwrap();
    let all = cards(&mut read).await.unwrap();
    let names: Vec<_> = all.iter().map(|c| c.name.as_str()).collect();
    // ASCII case folded, anything else by its bytes: "Ž" sorts after every ASCII letter.
    assert_eq!(names, ["ada Lovelace", "Bob", "Žofia"]);
    assert_eq!(all[0], ada_card);
    assert_eq!(
        all[1], bob,
        "a synced card keeps its etag, book, href and edit state"
    );
    assert_eq!(all[2].addresses, Vec::<String>::new());
    assert_eq!(card(&mut read, &bob.id).await.unwrap(), Some(bob.clone()));
    assert_eq!(
        cards_in_book(&mut read, BOOK).await.unwrap(),
        vec![bob.clone()]
    );
    assert_eq!(
        card_id_of(&store, "COUNTESS@example.test").await,
        Some(ada_card.id.clone())
    );
    assert_eq!(
        card_id_of(&store, "ada@example.test").await,
        Some(CardId("https://dav.example.test/book/bob.vcf".to_owned()).min(ada_card.id.clone())),
        "two cards list it: the first by id"
    );
    assert_eq!(card_id_of(&store, "carol@example.test").await, None);
    assert_eq!(card_id_of(&store, "not an address").await, None);
    drop(read);

    let moved = Card {
        addresses: vec!["ada@elsewhere.test".to_owned()],
        ..ada_card.clone()
    };
    committed!(store, w => put_card(&mut w, &moved).await.unwrap());
    assert_eq!(card_id_of(&store, "countess@example.test").await, None);
    assert_eq!(
        card_id_of(&store, "ada@elsewhere.test").await,
        Some(ada_card.id.clone())
    );

    let (forgot, _) = committed!(store, w => remove_card(&mut w, &bob.id).await.unwrap());
    let (again, _) = committed!(store, w => remove_card(&mut w, &bob.id).await.unwrap());
    assert!(forgot && !again);
    let mut read = store.read().await.unwrap();
    assert_eq!(card(&mut read, &bob.id).await.unwrap(), None);
    assert_eq!(card(&mut read, &moved.id).await.unwrap(), Some(moved));
}

#[tokio::test]
async fn a_card_of_no_book_is_refused_and_a_book_takes_its_cards_with_it() {
    let (_dir, store, _ada) = ada().await;
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        put_card(
            &mut write,
            &synced_card("https://dav.example.test/book/x.vcf", "X", &[])
        )
        .await,
        Err(StoreError::Conflict { .. })
    ));
    drop(write);

    committed!(store, w => {
        put_book(&mut w, &book_at(BOOK, None)).await.unwrap();
        put_card(&mut w, &synced_card("https://dav.example.test/book/a.vcf", "A", &["a@example.test"])).await.unwrap();
        put_card(&mut w, &local_card("l", "L", &["l@example.test"])).await.unwrap();
        put_group(&mut w, &Group {
            id: GroupId("https://dav.example.test/book/g.vcf".to_owned()),
            uid: None,
            name: "G".to_owned(),
            members: vec!["mailto:a@example.test".to_owned()],
            vcard: String::new(),
            etag: None,
            home: Home::Book { url: BOOK.to_owned(), href: "https://dav.example.test/book/g.vcf".to_owned(), edit: Edit::Edited },
        }).await.unwrap();
    });
    let (gone, _) = committed!(store, w => remove_book(&mut w, BOOK).await.unwrap());
    assert!(gone);
    let mut read = store.read().await.unwrap();
    let left: Vec<_> = cards(&mut read)
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(left, [CardId::local("l")]);
    assert_eq!(groups(&mut read).await.unwrap(), vec![]);
    drop(read);
    assert_eq!(count(&store, "SELECT count(*) FROM card_address").await, 1);
    assert_eq!(
        count(&store, "SELECT count(*) FROM card_group_member").await,
        0
    );
    let (again, _) = committed!(store, w => remove_book(&mut w, BOOK).await.unwrap());
    assert!(!again);
}

fn local_group(uid: &str, name: &str, members: &[&str]) -> Group {
    Group {
        id: GroupId::local(uid),
        uid: Some(uid.to_owned()),
        name: name.to_owned(),
        members: members.iter().map(|m| (*m).to_owned()).collect(),
        vcard: String::new(),
        etag: None,
        home: Home::Local,
    }
}

/// A synced group's card, with a property nothing here reads.
const FAMILY_CARD: &str = "BEGIN:VCARD\r\nVERSION:4.0\r\nKIND:group\r\nFN:Family\r\n\
                           MEMBER:mailto:mum@example.test\r\nX-ODDITY:1\r\nEND:VCARD\r\n";

#[tokio::test]
async fn groups_are_kept_listed_replaced_and_forgotten() {
    let (_dir, store, _ada) = ada().await;
    committed!(store, w => put_book(&mut w, &book_at(BOOK, None)).await.unwrap());
    let team = local_group(
        "urn:uuid:03a0e51f-d1aa-4385-8a53-e29025acd8af",
        "team",
        &[
            "mailto:ada@example.test",
            // Names a card nobody here has: kept all the same.
            "urn:uuid:ffffffff-0000-4000-8000-000000000000",
        ],
    );
    let href = "https://dav.example.test/book/family.vcf";
    let family = Group {
        id: GroupId(href.to_owned()),
        uid: None,
        name: "Family".to_owned(),
        members: vec!["mailto:mum@example.test".to_owned()],
        vcard: FAMILY_CARD.to_owned(),
        etag: Some("\"7\"".to_owned()),
        home: Home::Book {
            url: BOOK.to_owned(),
            href: href.to_owned(),
            edit: Edit::Synced,
        },
    };
    let empty = local_group("empty-1", "Āfter everyone", &[]);
    let ((), topics) = committed!(store, w => {
        for each in [&team, &family, &empty] {
            put_group(&mut w, each).await.unwrap();
        }
    });
    assert!(topics.areas.contains(Areas::CONTACTS));
    let mut read = store.read().await.unwrap();
    let listed = groups(&mut read).await.unwrap();
    let names: Vec<_> = listed.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Family", "team", "Āfter everyone"]);
    assert_eq!(listed[1], team, "members in order, the unknown one kept");
    assert_eq!(
        (listed[0].etag.as_deref(), listed[0].vcard.as_str()),
        (Some("\"7\""), FAMILY_CARD),
        "a synced group keeps the etag and the card text it came with"
    );
    assert_eq!(
        listed[2].members,
        Vec::<String>::new(),
        "a group of nobody is kept"
    );
    drop(read);

    let edited = Group {
        name: "The family".to_owned(),
        members: vec![
            "mailto:mum@example.test".to_owned(),
            "mailto:dad@example.test".to_owned(),
        ],
        home: Home::Book {
            url: BOOK.to_owned(),
            href: href.to_owned(),
            edit: Edit::Edited,
        },
        ..family.clone()
    };
    committed!(store, w => put_group(&mut w, &edited).await.unwrap());
    let (forgot, _) = committed!(store, w => remove_group(&mut w, &team.id).await.unwrap());
    let (again, _) = committed!(store, w => remove_group(&mut w, &team.id).await.unwrap());
    assert!(forgot && !again);
    let mut read = store.read().await.unwrap();
    assert_eq!(group(&mut read, &family.id).await.unwrap(), Some(edited));
    assert_eq!(group(&mut read, &team.id).await.unwrap(), None);
    let left: Vec<_> = groups(&mut read)
        .await
        .unwrap()
        .into_iter()
        .map(|g| g.name)
        .collect();
    assert_eq!(left, ["The family", "Āfter everyone"]);
}

// ------------------------------------------------------------------ VIPs

fn vip_of(address: &str, name: Option<&str>) -> Vip {
    Vip {
        address: address.to_owned(),
        name: name.map(str::to_owned),
    }
}

#[tokio::test]
async fn a_vip_is_marked_once_whatever_its_case_renamed_listed_and_unmarked() {
    let (_dir, store, _ada) = ada().await;
    let (marked, topics) = committed!(store, w => put_vip(&mut w, " Dana@Example.TEST ", Some("Dana"))
        .await
        .unwrap());
    assert_eq!(marked, vip_of("dana@example.test", Some("Dana")));
    assert!(topics.areas.contains(Areas::CONTACTS));
    assert_eq!(topics.threads, Touched::All, "a list of VIPs' mail changed");
    committed!(store, w => put_vip(&mut w, "<ada@example.test>", None).await.unwrap());
    // Marked again: still one, and no name given keeps the one there was.
    committed!(store, w => {
        put_vip(&mut w, "DANA@example.test", None).await.unwrap();
        put_vip(&mut w, "ada@example.test", Some("Ada L")).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(
        vips(&mut read).await.unwrap(),
        [
            vip_of("ada@example.test", Some("Ada L")),
            vip_of("dana@example.test", Some("Dana"))
        ]
    );
    drop(read);

    let mut write = store.write().await.unwrap();
    assert!(matches!(
        put_vip(&mut write, "not an address", None).await,
        Err(StoreError::Conflict { .. })
    ));
    drop(write);
    let (gone, _) = committed!(store, w => remove_vip(&mut w, "Ada@Example.test").await.unwrap());
    let (again, topics) =
        committed!(store, w => remove_vip(&mut w, "ada@example.test").await.unwrap());
    let (nobody, _) = committed!(store, w => remove_vip(&mut w, "nobody").await.unwrap());
    assert!(gone && !again && !nobody);
    assert!(topics.is_empty());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        vips(&mut read).await.unwrap(),
        [vip_of("dana@example.test", Some("Dana"))]
    );
}

#[tokio::test]
async fn a_vip_outlives_its_contact_and_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mail.db");
    {
        let store = Store::open(&path).await.unwrap();
        committed!(store, w => {
            put(&mut w, "dana@example.test", Some("Dana"), &Origin::Manual).await.unwrap();
            put_vip(&mut w, "dana@example.test", Some("Dana")).await.unwrap();
            assert!(remove(&mut w, "dana@example.test").await.unwrap());
        });
    }
    let store = Store::open(&path).await.unwrap();
    let mut read = store.read().await.unwrap();
    assert_eq!(
        vips(&mut read).await.unwrap(),
        [vip_of("dana@example.test", Some("Dana"))]
    );
}

// ------------------------------------------------------------------ codec

#[test]
fn every_contact_word_is_one_the_schema_checks() {
    use mail_logic::contact::learn::NameRank;
    let schema = include_str!("../../migrations/0001_baseline.sql");
    let words = Kind::WORDS
        .iter()
        .map(|(_, word)| *word)
        .chain(NameRank::WORDS.iter().map(|(_, word)| *word))
        .chain(Edit::WORDS.iter().map(|(_, word)| *word))
        .chain(["history", "manual", "book"]);
    for word in words {
        assert!(schema.contains(&format!("'{word}'")), "{word}");
    }
    for value in [Kind::Person, Kind::Bulk, Kind::Own] {
        assert_eq!(Kind::from_word(value.word()), Ok(value));
    }
    for value in [
        NameRank::Unnamed,
        NameRank::Received,
        NameRank::Written,
        NameRank::Given,
    ] {
        assert_eq!(NameRank::from_word(value.word()), Ok(value));
    }
    for value in [Edit::Synced, Edit::Edited, Edit::Refused] {
        assert_eq!(Edit::from_word(value.word()), Ok(value));
    }
    for origin in [
        Origin::History,
        Origin::Manual,
        Origin::Book("carddav:x".to_owned()),
    ] {
        let (word, source) = codec::origin_columns(&origin);
        assert_eq!(
            codec::origin_from(word, source.map(str::to_owned)),
            Ok(origin.clone())
        );
    }
    assert!(codec::origin_from("book", None).is_err());
}
