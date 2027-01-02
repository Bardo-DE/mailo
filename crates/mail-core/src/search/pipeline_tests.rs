//! A search's two answers: the matches in date order, and the few top results above them.

use jiff::Timestamp;
use mail_domain::{Filter, PageReq, ReadState, Sort, Star, ThreadId, ThreadSummary};

use mail_domain::Term;
use mail_logic::search::{Affinity, IN_SIGHT, Searched, Source, TOP_LIMIT, first, search_list};

use super::StoreSource;
use crate::support_tests::{at, sqlite_with, summary};

async fn searched(input: &str, store: &mail_store::Store) -> Searched {
    let mut read = store.read().await.unwrap();
    search_list(
        input,
        &mut StoreSource(&mut read),
        &Affinity::default(),
        &jiff::tz::TimeZone::UTC,
        &mail_logic::query::unnamed,
        first(100),
        at(10_000),
    )
    .await
    .unwrap_or_else(|why| panic!("{input:?} is not a regex: {why}"))
}

fn subjects(rows: &[ThreadSummary]) -> Vec<&str> {
    rows.iter().map(|row| row.subject.as_str()).collect()
}

#[tokio::test]
async fn the_list_is_newest_first_and_the_strip_is_best_first() {
    let mut mail = vec![
        ("Invoice for March", "the invoice is attached", 100),
        ("Weekly notes", "nothing about money", 300),
    ];
    mail.extend(
        (0..IN_SIGHT as i64).map(|n| ("Parking", "an invoice was mentioned once", 400 + n)),
    );
    let (_dir, store) = sqlite_with(&mail).await;
    let found = searched("invoice", &store).await;
    let mut listed = vec!["Parking"; IN_SIGHT];
    listed.push("Invoice for March");
    assert_eq!(subjects(&found.rows), listed, "the matches, newest first");
    let strip = found.top_results();
    assert_eq!(
        strip.first().map(|row| row.subject.as_str()),
        Some("Invoice for March"),
        "the subject hit leads the strip although it is the oldest: {:?}",
        subjects(&strip)
    );
    assert!(strip.len() <= TOP_LIMIT, "{:?}", subjects(&strip));
}

/// Matches that are all in sight are listed once, whatever order the best of them come in.
#[tokio::test]
async fn a_few_matches_are_not_listed_twice() {
    let (_dir, store) = sqlite_with(&[
        ("Invoice for March", "the invoice is attached", 100),
        ("Lunch", "and the invoice, again", 200),
        ("Parking", "an invoice was mentioned once", 400),
    ])
    .await;
    let found = searched("invoice", &store).await;
    assert_ne!(
        found.top.first().map(|(row, _)| row.id),
        found.rows.first().map(|row| row.id),
        "the best match is not the newest"
    );
    assert!(found.top_results().is_empty(), "the same mail twice");
}

#[tokio::test]
async fn operators_alone_list_without_a_strip() {
    let (_dir, store) = sqlite_with(&[
        ("Invoice for March", "the invoice is attached", 100),
        ("Lunch", "sandwiches", 200),
    ])
    .await;
    let found = searched("from:a@b.c", &store).await;
    assert_eq!(subjects(&found.rows), vec!["Lunch", "Invoice for March"]);
    assert!(found.top.is_empty(), "nothing to rank by: {:?}", found.top);
    assert!(found.top_results().is_empty());
}

#[tokio::test]
async fn a_strip_that_repeats_the_first_rows_is_not_shown() {
    let (_dir, store) = sqlite_with(&[
        ("Keyset cursors", "not offsets", 100),
        ("Lunch", "sandwiches", 200),
    ])
    .await;
    let found = searched("cursors", &store).await;
    assert_eq!(subjects(&found.rows), vec!["Keyset cursors"]);
    assert_eq!(
        found
            .top
            .iter()
            .map(|(row, _)| row.subject.as_str())
            .collect::<Vec<_>>(),
        vec!["Keyset cursors"],
        "the store did find a top result"
    );
    assert!(
        found.top_results().is_empty(),
        "one match is its own top result, and a strip of it says nothing"
    );
}

/// A source that writes down what it was asked.
#[derive(Default)]
struct Asked {
    listed: Vec<u32>,
    top: Vec<(usize, usize)>,
}

impl Source for Asked {
    async fn terms_with_prefix(&mut self, _: &str, _: usize) -> Vec<Term> {
        Vec::new()
    }

    async fn listed(
        &mut self,
        _: &Filter,
        _: Sort,
        page: PageReq,
        _: Timestamp,
    ) -> Vec<ThreadSummary> {
        self.listed.push(page.limit);
        // A full page, so the window the strip is handed can be told apart from none at all.
        (0..u128::from(page.limit))
            .map(|n| summary(n, "s", "", "a@b.c", 0, ReadState::Unread, Star::Unstarred))
            .collect()
    }

    async fn top(
        &mut self,
        _: &Filter,
        k: usize,
        window: &[ThreadId],
        _: Timestamp,
    ) -> Vec<(ThreadSummary, f64)> {
        self.top.push((k, window.len()));
        Vec::new()
    }
}

/// What was typed, the page limits `listed` was asked for, and the `(k, window size)` of each
/// `top`. The window is the page just listed, never a second search.
type AskedFor = (&'static str, &'static [u32], &'static [(usize, usize)]);

#[tokio::test]
async fn a_search_asks_for_one_page_and_a_bounded_window_never_every_match() {
    let cases: &[AskedFor] = &[
        ("the ", &[100], &[(TOP_LIMIT, 100)]),
        ("invoice from:a@b.c", &[100], &[(TOP_LIMIT, 100)]),
        ("\"lunch on friday\"", &[100], &[(TOP_LIMIT, 100)]),
        ("from:a@b.c is:unread", &[100], &[]),
    ];
    for (input, listed, top) in cases {
        let mut asked = Asked::default();
        search_list(
            input,
            &mut asked,
            &Affinity::default(),
            &jiff::tz::TimeZone::UTC,
            &mail_logic::query::unnamed,
            first(100),
            at(0),
        )
        .await
        .unwrap_or_else(|why| panic!("{input:?}: {why}"));
        assert_eq!(asked.listed, *listed, "{input:?}: listed");
        assert_eq!(asked.top, *top, "{input:?}: top");
    }
}
