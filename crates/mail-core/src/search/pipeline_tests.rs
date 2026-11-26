//! A search's two answers: the matches in date order, and the few top results above them.

use std::cell::RefCell;

use jiff::Timestamp;
use mail_domain::{Filter, PageReq, ReadState, Star, ThreadId, ThreadSummary};

use mail_domain::Term;
use mail_logic::search::{Affinity, Searched, Source, TOP_LIMIT, first, search_list};

use super::StoreSource;
use crate::support_tests::{at, sqlite_with, summary};

fn searched(input: &str, store: &mail_store::SqliteStore) -> Searched {
    search_list(
        input,
        &StoreSource(store),
        &Affinity::default(),
        &jiff::tz::TimeZone::UTC,
        &mail_logic::query::unnamed,
        first(100),
        at(10_000),
    )
    .unwrap_or_else(|why| panic!("{input:?} is not a regex: {why}"))
}

fn subjects(rows: &[ThreadSummary]) -> Vec<&str> {
    rows.iter().map(|row| row.subject.as_str()).collect()
}

#[test]
fn the_list_is_newest_first_and_the_strip_is_best_first() {
    let store = sqlite_with(&[
        ("Invoice for March", "the invoice is attached", 100),
        ("Lunch", "and the invoice, again", 200),
        ("Weekly notes", "nothing about money", 300),
        ("Parking", "an invoice was mentioned once", 400),
    ]);
    let found = searched("invoice", &store);
    assert_eq!(
        subjects(&found.rows),
        vec!["Parking", "Lunch", "Invoice for March"],
        "the matches, newest first"
    );
    let strip = found.top_results();
    assert_eq!(
        strip.first().map(|row| row.subject.as_str()),
        Some("Invoice for March"),
        "the subject hit leads the strip although it is the oldest: {:?}",
        subjects(&strip)
    );
    assert!(strip.len() <= TOP_LIMIT, "{:?}", subjects(&strip));
}

#[test]
fn operators_alone_list_without_a_strip() {
    let store = sqlite_with(&[
        ("Invoice for March", "the invoice is attached", 100),
        ("Lunch", "sandwiches", 200),
    ]);
    let found = searched("from:a@b.c", &store);
    assert_eq!(subjects(&found.rows), vec!["Lunch", "Invoice for March"]);
    assert!(found.top.is_empty(), "nothing to rank by: {:?}", found.top);
    assert!(found.top_results().is_empty());
}

#[test]
fn a_strip_that_repeats_the_first_rows_is_not_shown() {
    let store = sqlite_with(&[
        ("Keyset cursors", "not offsets", 100),
        ("Lunch", "sandwiches", 200),
    ]);
    let found = searched("cursors", &store);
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
    listed: RefCell<Vec<u32>>,
    top: RefCell<Vec<(usize, usize)>>,
}

impl Source for Asked {
    fn terms_with_prefix(&self, _: &str, _: usize) -> Vec<Term> {
        Vec::new()
    }

    fn listed(&self, _: &Filter, page: PageReq, _: Timestamp) -> Vec<ThreadSummary> {
        self.listed.borrow_mut().push(page.limit);
        // A full page, so the window the strip is handed can be told apart from none at all.
        (0..u128::from(page.limit))
            .map(|n| summary(n, "s", "", "a@b.c", 0, ReadState::Unread, Star::Unstarred))
            .collect()
    }

    fn top(
        &self,
        _: &Filter,
        k: usize,
        window: &[ThreadId],
        _: Timestamp,
    ) -> Vec<(ThreadSummary, f64)> {
        self.top.borrow_mut().push((k, window.len()));
        Vec::new()
    }
}

/// What was typed, the page limits `listed` was asked for, and the `(k, window size)` of each
/// `top`. The window is the page just listed, never a second search.
type AskedFor = (&'static str, &'static [u32], &'static [(usize, usize)]);

#[test]
fn a_search_asks_for_one_page_and_a_bounded_window_never_every_match() {
    let cases: &[AskedFor] = &[
        ("the ", &[100], &[(TOP_LIMIT, 100)]),
        ("invoice from:a@b.c", &[100], &[(TOP_LIMIT, 100)]),
        ("\"lunch on friday\"", &[100], &[(TOP_LIMIT, 100)]),
        ("from:a@b.c is:unread", &[100], &[]),
    ];
    for (input, listed, top) in cases {
        let asked = Asked::default();
        search_list(
            input,
            &asked,
            &Affinity::default(),
            &jiff::tz::TimeZone::UTC,
            &mail_logic::query::unnamed,
            first(100),
            at(0),
        )
        .unwrap_or_else(|why| panic!("{input:?}: {why}"));
        assert_eq!(*asked.listed.borrow(), *listed, "{input:?}: listed");
        assert_eq!(*asked.top.borrow(), *top, "{input:?}: top");
    }
}
