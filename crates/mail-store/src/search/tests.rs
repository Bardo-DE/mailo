use jiff::Timestamp;
use mail_domain::{
    AccountId, Address, Filter, Inline, MessageId, Page, PageReq, SortDir, TextMatch, ThreadId,
    ThreadSummary,
};
use sqlx::Row;

use super::*;
use crate::Store;
use crate::fixture::{self, at, blob, committed, hash, id, listed, open, person, record};
use crate::in_list::IN_LIST;
use crate::message::{self, Body, Content, Part, Record};
use crate::thread::{ListQuery, Place, Scope, ThreadOrder, ThreadRow};

async fn account() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    (dir, store, ada)
}

fn everywhere() -> Scope {
    Scope {
        account: None,
        place: Place::Everywhere,
    }
}

fn now() -> Timestamp {
    at(50_000_000)
}

fn contains(words: &str) -> Filter {
    Filter::Text(TextMatch::Contains(words.to_owned()))
}

fn phrase(words: &str) -> Filter {
    Filter::Text(TextMatch::Exact(words.to_owned()))
}

fn first(limit: u32) -> PageReq {
    PageReq { after: None, limit }
}

/// The threads a search finds, newest first.
async fn found(store: &Store, filter: &Filter) -> Vec<ThreadId> {
    let mut read = store.read().await.unwrap();
    listed(&mut read, filter, &everywhere(), now(), &first(100))
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|row| row.id)
        .collect()
}

/// How many messages the index holds.
async fn indexed(store: &Store) -> i64 {
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar("SELECT count(*) FROM message_fts_docsize")
        .fetch_one(read.connection())
        .await
        .unwrap()
}

fn attachment(name: &str) -> Part {
    Part {
        name: Some(name.to_owned()),
        mime: "application/pdf".to_owned(),
        size: 10,
        inline: Inline::Attached,
        content: Content::Held(hash(2)),
    }
}

fn whole(text: &str) -> Body {
    Body::Whole {
        raw: hash(1),
        text: Some(text.to_owned()),
    }
}

/// A message in a thread of its own that has a word in each field a search reads.
fn full(ada: &AccountId, n: u32) -> (ThreadId, Record) {
    let thread = ThreadId::generate();
    let mut r = record(ada, thread, n);
    r.subject = "Quarterly zebra".to_owned();
    r.from = Some(Address::named(
        "Grace Hopper",
        "grace@navy.test".parse().unwrap(),
    ));
    r.to = vec![Address::named(
        "Linus",
        "linus@kernel.test".parse().unwrap(),
    )];
    r.cc = vec![Address::named(
        "Margaret",
        "margaret@apollo.test".parse().unwrap(),
    )];
    r.bcc = vec![person("secret@hidden.test")];
    r.body = whole("the okapi is here");
    r.parts = vec![attachment("tarantula-2026.pdf")];
    (thread, r)
}

#[tokio::test]
async fn a_message_is_found_by_each_field_the_index_holds() {
    let (_dir, store, ada) = account().await;
    let (thread, r) = full(&ada, 1);
    let (other, mut o) = full(&ada, 2);
    o.subject = "Something else".to_owned();
    o.from = Some(person("zed@else.test"));
    o.to = vec![person("yan@else.test")];
    o.cc = Vec::new();
    o.body = whole("nothing in common");
    o.parts = Vec::new();
    fixture::put(&store, &[r, o]).await;

    for word in [
        "zebra",
        "QUARTERLY",
        "hopper",
        "grace",
        "navy",
        "linus",
        "kernel",
        "margaret",
        "apollo",
        "okapi",
        "tarantula",
        "2026",
        "linus okapi",
    ] {
        assert_eq!(found(&store, &contains(word)).await, [thread], "{word}");
    }
    assert_eq!(found(&store, &contains("zed")).await, [other]);
    assert_eq!(found(&store, &contains("common")).await, [other]);
    // A blind copy is not found by.
    for word in ["secret", "hidden"] {
        assert!(found(&store, &contains(word)).await.is_empty(), "{word}");
    }
    assert!(found(&store, &contains("giraffe")).await.is_empty());
}

#[tokio::test]
async fn words_fold_case_and_accents_and_a_needle_with_none_finds_nothing() {
    let (_dir, store, ada) = account().await;
    let (thread, mut r) = full(&ada, 1);
    r.subject = "Résumé of Ünicode".to_owned();
    fixture::put(&store, &[r]).await;

    assert_eq!(found(&store, &contains("resume")).await, [thread]);
    assert_eq!(found(&store, &contains("RÉSUMÉ")).await, [thread]);
    assert_eq!(found(&store, &contains("unicode")).await, [thread]);
    assert!(found(&store, &contains("")).await.is_empty());
    assert!(found(&store, &contains("%% --")).await.is_empty());
}

#[tokio::test]
async fn a_needle_is_data_and_never_query_syntax() {
    let (_dir, store, ada) = account().await;
    let (thread, r) = full(&ada, 1);
    fixture::put(&store, &[r]).await;

    // Each needle is its words, all of which a thread must have; `OR`, `NOT`, `NEAR`, `*`, `^`
    // and a quote are words or nothing, never operators.
    let cases: [(&str, bool); 8] = [
        ("zebra OR giraffe", false),
        ("zebra NOT okapi", false),
        ("NEAR(zebra okapi)", false),
        ("zeb*", false),
        ("^zebra", true),
        ("\"zebra", true),
        ("zebra\" OR \"giraffe", false),
        ("zebra-okapi", true),
    ];
    for (needle, hit) in cases {
        let expected: Vec<ThreadId> = if hit { vec![thread] } else { Vec::new() };
        assert_eq!(found(&store, &contains(needle)).await, expected, "{needle}");
    }
}

#[tokio::test]
async fn a_thread_is_searched_as_one_text_and_a_phrase_within_one_message() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut first_message = record(&ada, thread, 1);
    first_message.subject = "Ada".to_owned();
    first_message.body = whole("see you friday");
    let mut reply = record(&ada, thread, 2);
    reply.subject = "Re: Ada".to_owned();
    reply.body = whole("lunch then");
    fixture::put(&store, &[first_message, reply]).await;

    // Words in different messages of one thread: found.
    assert_eq!(found(&store, &contains("friday lunch")).await, [thread]);
    // A phrase is adjacent words, in order, in one message.
    assert_eq!(found(&store, &phrase("see you friday")).await, [thread]);
    assert_eq!(found(&store, &phrase("lunch then")).await, [thread]);
    assert!(found(&store, &phrase("friday lunch")).await.is_empty());
    assert!(found(&store, &phrase("friday see")).await.is_empty());
}

#[tokio::test]
async fn a_body_that_arrives_later_is_indexed_and_what_was_indexed_stays() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut r = record(&ada, thread, 1);
    r.subject = "Headers first".to_owned();
    let id = r.id;
    fixture::put(&store, std::slice::from_ref(&r)).await;
    assert_eq!(indexed(&store).await, 1);
    assert_eq!(found(&store, &contains("headers")).await, [thread]);
    assert!(found(&store, &contains("okapi")).await.is_empty());

    // The body arrives by its own write.
    committed!(store, w => {
        blob(&mut w, hash(3)).await;
        blob(&mut w, hash(2)).await;
        message::set_body(&mut w, id, hash(3), Some("the okapi arrives"), &[attachment("later.pdf")])
            .await
            .unwrap();
    });
    assert_eq!(indexed(&store).await, 1);
    assert_eq!(found(&store, &contains("okapi")).await, [thread]);
    assert_eq!(found(&store, &contains("later")).await, [thread]);
    assert_eq!(found(&store, &contains("headers")).await, [thread]);

    // Fetched again with other text and no parts: what it said and carried is gone.
    committed!(store, w => {
        message::set_body(&mut w, id, hash(3), Some("the gnu arrives"), &[]).await.unwrap();
    });
    assert_eq!(indexed(&store).await, 1);
    assert!(found(&store, &contains("okapi")).await.is_empty());
    assert!(found(&store, &contains("later")).await.is_empty());
    assert_eq!(found(&store, &contains("gnu")).await, [thread]);
}

#[tokio::test]
async fn a_held_message_that_arrives_whole_is_indexed_by_the_write_that_fills_it() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut headers = record(&ada, thread, 1);
    headers.subject = "Lunch".to_owned();
    fixture::put(&store, std::slice::from_ref(&headers)).await;
    assert!(found(&store, &contains("okapi")).await.is_empty());

    let mut whole_one = headers.clone();
    whole_one.id = MessageId::generate();
    whole_one.body = whole("an okapi at lunch");
    fixture::put(&store, &[whole_one]).await;

    assert_eq!(indexed(&store).await, 1);
    assert_eq!(found(&store, &contains("okapi")).await, [thread]);
}

#[tokio::test]
async fn a_message_put_again_stays_one_row_of_the_index() {
    let (_dir, store, ada) = account().await;
    let (thread, r) = full(&ada, 1);
    fixture::put(&store, std::slice::from_ref(&r)).await;
    fixture::put(&store, &[r]).await;
    assert_eq!(indexed(&store).await, 1);
    assert_eq!(found(&store, &contains("zebra")).await, [thread]);
}

#[tokio::test]
async fn deleted_messages_are_gone_from_the_index_and_from_results() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut keep = record(&ada, thread, 1);
    keep.subject = "Keep okapi".to_owned();
    let mut dropped = record(&ada, thread, 2);
    dropped.subject = "Drop zebra".to_owned();
    dropped.date = at(5_000);
    let (alone, lone) = full(&ada, 3);
    let drop_id = dropped.id;
    let lone_id = lone.id;
    fixture::put(&store, &[keep, dropped, lone]).await;
    assert_eq!(indexed(&store).await, 3);
    assert_eq!(found(&store, &contains("zebra")).await.len(), 2);

    let (gone, _) = committed!(store, w => message::delete(&mut w, &[drop_id]).await.unwrap());
    assert_eq!(gone, [drop_id]);
    assert_eq!(indexed(&store).await, 2);
    // The thread stays, for the message that stays; the word of the deleted one is not in it.
    assert!(found(&store, &contains("drop")).await.is_empty());
    assert_eq!(found(&store, &contains("keep")).await, [thread]);
    assert_eq!(found(&store, &contains("zebra")).await, [alone]);

    // The last message of a thread takes the thread with it.
    committed!(store, w => message::delete(&mut w, &[lone_id]).await.unwrap());
    assert_eq!(indexed(&store).await, 1);
    assert!(found(&store, &contains("zebra")).await.is_empty());
}

#[tokio::test]
async fn a_row_id_that_is_used_again_does_not_bring_the_old_words_back() {
    let (_dir, store, ada) = account().await;
    let (_, old) = full(&ada, 1);
    let old_id = old.id;
    fixture::put(&store, &[old]).await;
    committed!(store, w => message::delete(&mut w, &[old_id]).await.unwrap());

    let thread = ThreadId::generate();
    let mut new = record(&ada, thread, 2);
    new.subject = "Fresh".to_owned();
    fixture::put(&store, &[new]).await;
    assert!(found(&store, &contains("zebra")).await.is_empty());
    assert_eq!(found(&store, &contains("fresh")).await, [thread]);
}

#[tokio::test]
async fn forgetting_an_account_empties_its_part_of_the_index() {
    let (_dir, store, ada) = account().await;
    let eve = id("eve");
    fixture::add(&store, &eve, "eve@example.test").await;
    let (_, mine) = full(&ada, 1);
    let (theirs, other) = full(&eve, 2);
    fixture::put(&store, &[mine, other]).await;
    assert_eq!(indexed(&store).await, 2);

    committed!(store, w => forget_account(&mut w, &ada).await.unwrap());
    assert_eq!(indexed(&store).await, 1);
    assert_eq!(found(&store, &contains("zebra")).await, [theirs]);
}

#[tokio::test]
async fn a_search_pages_newest_first_and_each_thread_is_met_once() {
    let (_dir, store, ada) = account().await;
    let mut records = Vec::new();
    let mut threads = Vec::new();
    for n in 0..7u32 {
        let thread = ThreadId::generate();
        let mut r = record(&ada, thread, n + 1);
        r.subject = format!("okapi number {n}");
        // Two of them share a date, so the id has to settle the order.
        r.date = at(1_000 * i64::from(n.min(5)));
        threads.push(thread);
        records.push(r);
    }
    let mut noise = record(&ada, ThreadId::generate(), 20);
    noise.subject = "zebra".to_owned();
    records.push(noise);
    fixture::put(&store, &records).await;

    let filter = contains("okapi");
    let all = found(&store, &filter).await;
    assert_eq!(all.len(), 7);

    let mut paged: Vec<ThreadId> = Vec::new();
    let mut after = None;
    loop {
        let mut read = store.read().await.unwrap();
        let page = listed(
            &mut read,
            &filter,
            &everywhere(),
            now(),
            &PageReq { after, limit: 3 },
        )
        .await
        .unwrap();
        assert!(page.items.len() <= 3);
        paged.extend(page.items.iter().map(|row| row.id));
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(paged, all);
    // The oldest is last.
    assert!(all.last() == threads.first());
}

#[tokio::test]
async fn a_bad_cursor_is_refused_not_ignored() {
    let (_dir, store, _ada) = account().await;
    let mut read = store.read().await.unwrap();
    let result = listed(
        &mut read,
        &Filter::All,
        &everywhere(),
        now(),
        &PageReq {
            after: Some(mail_domain::Cursor("not a cursor".to_owned())),
            limit: 3,
        },
    )
    .await;
    assert!(matches!(result, Err(StoreError::Unreadable { .. })));
}

#[tokio::test]
async fn a_search_is_scoped_by_account_and_place() {
    let (_dir, store, ada) = account().await;
    let eve = id("eve");
    fixture::add(&store, &eve, "eve@example.test").await;
    let (mine, a) = full(&ada, 1);
    let (theirs, mut b) = full(&eve, 2);
    b.role = mail_domain::MailboxRole::Archive;
    fixture::put(&store, &[a, b]).await;

    let mut read = store.read().await.unwrap();
    let ids = |page: Page<ThreadRow>| page.items.into_iter().map(|row| row.id).collect::<Vec<_>>();
    let filter = contains("zebra");
    let both = listed(&mut read, &filter, &everywhere(), now(), &first(10))
        .await
        .unwrap();
    assert_eq!(ids(both).len(), 2);
    let one = listed(&mut read, &filter, &Scope::account(&ada), now(), &first(10))
        .await
        .unwrap();
    assert_eq!(ids(one), [mine]);
    let archived = listed(
        &mut read,
        &filter,
        &Scope::role(&eve, mail_domain::MailboxRole::Archive),
        now(),
        &first(10),
    )
    .await
    .unwrap();
    assert_eq!(ids(archived), [theirs]);
    let none = listed(
        &mut read,
        &filter,
        &Scope::role(&eve, mail_domain::MailboxRole::Inbox),
        now(),
        &first(10),
    )
    .await
    .unwrap();
    assert!(ids(none).is_empty());
}

#[tokio::test]
async fn top_hits_are_the_best_of_the_window_and_only_those_a_text_clause_hits() {
    let (_dir, store, ada) = account().await;
    let mut records = Vec::new();
    let mut make = |n: u32, subject: &str, body: &str, date: i64| {
        let thread = ThreadId::generate();
        let mut r = record(&ada, thread, n);
        r.subject = subject.to_owned();
        r.body = whole(body);
        r.date = at(date);
        records.push(r);
        thread
    };
    let many = make(1, "okapi", "okapi okapi okapi okapi", 1_000);
    let one = make(
        2,
        "okapi",
        "a long text about other things entirely and so on",
        3_000,
    );
    let none = make(3, "zebra", "nothing", 2_000);
    fixture::put(&store, &records).await;

    let filter = contains("okapi");
    let window = vec![many, one, none];
    let mut read = store.read().await.unwrap();
    let hits = top_hits(&mut read, &filter, 10, &window).await.unwrap();
    let ranked: Vec<ThreadId> = hits.iter().map(|(row, _)| row.id).collect();
    assert_eq!(ranked, [many, one]);
    assert!(hits[0].1 >= hits[1].1);

    // At most k, and only from the window.
    let best = top_hits(&mut read, &filter, 1, &window).await.unwrap();
    assert_eq!(best.len(), 1);
    assert_eq!(best[0].0.id, many);
    let narrowed = top_hits(&mut read, &filter, 10, &[one, none])
        .await
        .unwrap();
    assert_eq!(narrowed.len(), 1);
    assert_eq!(narrowed[0].0.id, one);

    // No text clause, nothing to rank by; a negated one ranks nothing either.
    assert!(
        top_hits(&mut read, &Filter::All, 10, &window)
            .await
            .unwrap()
            .is_empty()
    );
    let negated = Filter::Not(Box::new(contains("okapi")));
    assert!(
        top_hits(&mut read, &negated, 10, &window)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        top_hits(&mut read, &filter, 0, &window)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        top_hits(&mut read, &filter, 10, &[])
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_window_longer_than_one_list_is_ranked_whole() {
    let (_dir, store, ada) = account().await;
    let mut records = Vec::new();
    let mut window = Vec::new();
    for n in 0..(IN_LIST as u32 + 20) {
        let thread = ThreadId::generate();
        let mut r = record(&ada, thread, n + 1);
        r.subject = "okapi".to_owned();
        records.push(r);
        window.push(thread);
    }
    fixture::put(&store, &records).await;
    let mut read = store.read().await.unwrap();
    let hits = top_hits(&mut read, &contains("okapi"), 1_000, &window)
        .await
        .unwrap();
    assert_eq!(hits.len(), window.len());
}

#[tokio::test]
async fn the_highlight_is_cut_from_the_text_the_store_holds() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut r = record(&ada, thread, 1);
    r.body = whole("Please send the Résumé of Ada soon.");
    let with = r.id;
    let mut headers = record(&ada, thread, 2);
    headers.date = at(9_000);
    let without = headers.id;
    fixture::put(&store, &[r, headers]).await;

    let mut read = store.read().await.unwrap();
    let words = words(&contains("resume ada"));
    assert_eq!(words, ["resume", "ada"]);
    let found = highlight(&mut read, with, &words).await.unwrap().unwrap();
    let shown: Vec<&str> = found
        .marks
        .iter()
        .map(|range| &found.snippet[range.clone()])
        .collect();
    assert_eq!(shown, ["Résumé", "Ada"]);
    assert_eq!(
        highlight(&mut read, with, &["giraffe".to_owned()])
            .await
            .unwrap(),
        None
    );
    assert_eq!(highlight(&mut read, without, &words).await.unwrap(), None);
    assert_eq!(
        highlight(&mut read, MessageId::generate(), &words)
            .await
            .unwrap(),
        None
    );
}

#[test]
fn the_words_and_needles_of_a_filter_are_those_a_thread_is_found_by() {
    let ada = contains("Ada Lunch");
    let exact = phrase("see you");
    let hidden = Filter::Not(Box::new(contains("secret")));
    let filter = Filter::And(vec![
        ada,
        Filter::Or(vec![
            exact,
            Filter::Subject(TextMatch::Contains("x".into())),
        ]),
        hidden,
        contains("ada"),
    ]);
    assert_eq!(words(&filter), ["ada", "lunch", "see", "you"]);
    assert_eq!(needles(&filter), ["\"ada\"", "\"lunch\"", "\"see you\""]);
    assert_eq!(
        match_args(&TextMatch::Contains("%%".into())),
        Vec::<String>::new()
    );
    assert_eq!(quoted("a\"b"), "\"a\"\"b\"");
}

/// How the engine runs `sql`, one line a step.
async fn plan(store: &Store, mut builder: QueryBuilder<Sqlite>) -> Vec<String> {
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
async fn a_text_search_is_answered_by_the_index_not_by_reading_every_message() {
    let (_dir, store, ada) = account().await;
    let (_, r) = full(&ada, 1);
    fixture::put(&store, &[r]).await;

    let builder = crate::thread::page_builder(
        &ListQuery {
            scope: everywhere(),
            filter: contains("zebra"),
            now: now(),
            order: ThreadOrder::Date,
            dir: SortDir::Desc,
            unread_only: false,
            snoozed_past: None,
            page: first(10),
        },
        false,
        "EXPLAIN QUERY PLAN ",
    )
    .unwrap();
    let steps = plan(&store, builder).await;
    assert!(
        steps
            .iter()
            .any(|step| step.contains("message_fts") && step.contains("VIRTUAL TABLE INDEX")),
        "the index is not searched: {steps:#?}"
    );
    // No step reads the messages whole to find a word.
    assert!(
        !steps
            .iter()
            .any(|step| step.starts_with("SCAN message") && !step.contains("INDEX")),
        "{steps:#?}"
    );
}

#[tokio::test]
async fn a_found_row_is_the_row_the_list_shows_and_the_index_holds_one_row_of_it() {
    let (_dir, store, ada) = account().await;
    let (thread, r) = full(&ada, 1);
    fixture::put(&store, &[r]).await;
    let mut read = store.read().await.unwrap();
    let page = listed(
        &mut read,
        &contains("zebra"),
        &everywhere(),
        now(),
        &first(10),
    )
    .await
    .unwrap();
    let people = crate::thread::people(&mut read, &[thread]).await.unwrap();
    let summary: ThreadSummary = page.items[0].clone().summary(people[&thread].clone());
    assert_eq!(summary.id, thread);
    assert_eq!(summary.subject, "Quarterly zebra");
    drop(read);
    assert_eq!(indexed(&store).await, 1);
}

/// A message in a thread of its own, with `subject` and `body` as the words it is indexed by,
/// from nobody so that no address adds a word.
fn saying(account: &AccountId, n: u32, subject: &str, body: &str) -> Record {
    let mut r = record(account, ThreadId::generate(), n);
    r.subject = subject.to_owned();
    r.from = None;
    r.to = Vec::new();
    r.body = whole(body);
    r
}

async fn terms(store: &Store, prefix: &str, limit: usize) -> Vec<(String, u64)> {
    let mut read = store.read().await.unwrap();
    terms_with_prefix(&mut read, prefix, limit)
        .await
        .unwrap()
        .into_iter()
        .map(|term| (term.text, term.docs))
        .collect()
}

fn counted(terms: &[(&str, u64)]) -> Vec<(String, u64)> {
    terms
        .iter()
        .map(|(text, docs)| ((*text).to_owned(), *docs))
        .collect()
}

#[tokio::test]
async fn the_terms_of_a_prefix_come_most_frequent_first_over_every_account_and_follow_deletions() {
    let (_dir, store, ada) = account().await;
    let eve = id("eve");
    fixture::add(&store, &eve, "eve@example.test").await;
    let first = saying(&ada, 1, "Zebra", "zealous zeal");
    let second = saying(&ada, 2, "Zebra zinc", "zeal");
    let theirs = saying(&eve, 3, "Zenith", "zeal");
    fixture::put(&store, &[first.clone(), second, theirs]).await;

    // How many messages hold each, whatever the account; equally many, by the text.
    assert_eq!(
        terms(&store, "ze", 10).await,
        counted(&[("zeal", 3), ("zebra", 2), ("zealous", 1), ("zenith", 1)])
    );
    assert_eq!(
        terms(&store, "ze", 2).await,
        counted(&[("zeal", 3), ("zebra", 2)])
    );
    assert_eq!(
        terms(&store, "zea", 10).await,
        counted(&[("zeal", 3), ("zealous", 1)])
    );
    assert_eq!(
        terms(&store, "zeal", 10).await,
        counted(&[("zeal", 3), ("zealous", 1)])
    );
    assert_eq!(terms(&store, "zinc", 10).await, counted(&[("zinc", 1)]));
    assert!(terms(&store, "ze", 0).await.is_empty());
    assert!(terms(&store, "nothing", 10).await.is_empty());
    // The prefix is folded as a query is: case, and no wildcard.
    assert_eq!(
        terms(&store, "ZEA", 10).await,
        terms(&store, "zea", 10).await
    );
    for unfolded in ["", "%", "_", "ze zi"] {
        assert!(terms(&store, unfolded, 10).await.is_empty(), "{unfolded:?}");
    }

    // A message deleted takes its words, and the count of those it shared.
    committed!(store, w => message::delete(&mut w, &[first.id]).await.unwrap());
    assert_eq!(
        terms(&store, "ze", 10).await,
        counted(&[("zeal", 2), ("zebra", 1), ("zenith", 1)])
    );
    // And an account forgotten, its own.
    committed!(store, w => forget_account(&mut w, &eve).await.unwrap());
    assert_eq!(
        terms(&store, "ze", 10).await,
        counted(&[("zeal", 1), ("zebra", 1)])
    );
}

#[tokio::test]
async fn a_term_is_the_folded_token_and_a_pair_of_ideographs_says_it_is_one() {
    let (_dir, store, ada) = account().await;
    fixture::put(
        &store,
        &[
            saying(&ada, 1, "Résumé", "電子郵件"),
            saying(&ada, 2, "Resume again", "x"),
        ],
    )
    .await;
    assert_eq!(terms(&store, "Rés", 10).await, counted(&[("resume", 2)]));
    let mut read = store.read().await.unwrap();
    let found = terms_with_prefix(&mut read, "電", 10).await.unwrap();
    assert!(!found.is_empty());
    for term in &found {
        assert_eq!(term.cjk_bigram, term.text.chars().count() == 2, "{term:?}");
    }
    assert!(
        found
            .iter()
            .any(|term| term.text == "電子" && term.cjk_bigram)
    );
    let word = terms_with_prefix(&mut read, "res", 10).await.unwrap();
    assert!(word.iter().all(|term| !term.cjk_bigram));
}

#[tokio::test]
async fn the_vocabulary_is_a_virtual_table_over_the_index_and_holds_no_rows_of_its_own() {
    let (_dir, store, _ada) = account().await;
    let mut read = store.read().await.unwrap();
    let kind: String = sqlx::query_scalar(
        "SELECT type FROM pragma_table_list WHERE schema = 'main' AND name = 'message_fts_vocab'",
    )
    .fetch_one(read.connection())
    .await
    .unwrap();
    assert_eq!(kind, "virtual");
}
