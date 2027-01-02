//! The expanded filter's threads cover the plain `Text` filter's threads.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use mail_domain::filter::search_tokens;
use mail_domain::*;
use mail_store::Read;
use proptest::prelude::*;

use mail_logic::search::{Source, expand, parse};

use super::StoreSource;
use crate::support_tests::{self as support, at};

const WORDS: &[&str] = &[
    "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet",
    "kilo", "lima", "郵件",
];

struct Indexed<'a> {
    terms: Vec<Term>,
    read: &'a mut Read,
}

impl Source for Indexed<'_> {
    async fn terms_with_prefix(&mut self, prefix: &str, limit: usize) -> Vec<Term> {
        let mut terms: Vec<Term> = self
            .terms
            .iter()
            .filter(|term| term.text.starts_with(prefix))
            .cloned()
            .collect();
        terms.sort_by(|a, b| b.docs.cmp(&a.docs).then(a.text.cmp(&b.text)));
        terms.truncate(limit);
        terms
    }

    async fn listed(
        &mut self,
        filter: &Filter,
        sort: Sort,
        page: PageReq,
        now: Timestamp,
    ) -> Vec<ThreadSummary> {
        Source::listed(&mut StoreSource(&mut *self.read), filter, sort, page, now).await
    }

    async fn top(
        &mut self,
        filter: &Filter,
        k: usize,
        window: &[ThreadId],
        now: Timestamp,
    ) -> Vec<(ThreadSummary, f64)> {
        Source::top(&mut StoreSource(&mut *self.read), filter, k, window, now).await
    }
}

/// The first thousand threads `filter` fits, newest first.
async fn listed(read: &mut Read, filter: &Filter, now: Timestamp) -> Vec<ThreadSummary> {
    crate::read::threads(
        read,
        &Query {
            filter: filter.clone(),
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq {
                after: None,
                limit: 1000,
            },
        },
        now,
    )
    .await
    .expect("list")
    .items
}

/// Each token of the index, with how many threads hold it.
async fn vocabulary(read: &mut Read, now: Timestamp) -> Vec<Term> {
    let mut docs: BTreeMap<String, u64> = BTreeMap::new();
    for summary in listed(read, &Filter::All, now).await {
        let thread = crate::read::thread(read, summary.id)
            .await
            .expect("thread")
            .expect("a listed thread is held");
        let mut tokens = BTreeSet::new();
        for id in thread.messages {
            let message = crate::read::message(read, id)
                .await
                .expect("message")
                .expect("a listed message is held");
            tokens.extend(search_tokens(&message.subject));
            if let Some(text) = message.body.text() {
                tokens.extend(search_tokens(text));
            }
            if let Some(from) = &message.from {
                tokens.extend(search_tokens(&from.email));
            }
        }
        for token in tokens {
            *docs.entry(token).or_default() += 1;
        }
    }
    docs.into_iter()
        .map(|(text, count)| Term {
            cjk_bigram: text.chars().count() == 2 && text.chars().all(|ch| !ch.is_ascii()),
            text,
            docs: count,
        })
        .collect()
}

/// The threads `filter` fits.
async fn matching(read: &mut Read, filter: &Filter, now: Timestamp) -> BTreeSet<ThreadId> {
    listed(read, filter, now)
        .await
        .into_iter()
        .map(|summary| summary.id)
        .collect()
}

fn spec() -> impl Strategy<Value = (Vec<usize>, Vec<usize>)> {
    (
        prop::collection::vec(0..WORDS.len(), 1..3),
        prop::collection::vec(0..WORDS.len(), 0..3),
    )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    #[test]
    fn expanded_ids_cover_the_plain_text_ids(
        rows in prop::collection::vec(spec(), 1..5),
        word in 0..WORDS.len(),
        prefix_len in 1usize..9,
    ) {
        let now = at(5_000);
        let full = WORDS[word];
        let take = prefix_len.clamp(1, full.chars().count());
        let query: String = full.chars().take(take).collect();
        let (filter, plain_ids, expanded_ids) = support::block_on(async {
            let (_dir, store) = support::sqlite_with(&[]).await;
            for (i, (subject, body)) in rows.iter().enumerate() {
                let subject = subject.iter().map(|n| WORDS[*n]).collect::<Vec<_>>().join(" ");
                let body = body.iter().map(|n| WORDS[*n]).collect::<Vec<_>>().join(" ");
                support::remember(&store, i as u128, &subject, &body, i as i64).await;
            }
            let mut read = store.read().await.expect("a read");
            let terms = vocabulary(&mut read, now).await;
            let parsed = parse(&query, &jiff::tz::TimeZone::UTC, &mail_logic::query::unnamed);
            let mut indexed = Indexed { terms, read: &mut read };
            let expansion = expand(&parsed, &mut indexed).await;
            let plain = Filter::Text(TextMatch::Contains(query.clone()));
            let expanded_ids = matching(&mut read, &expansion.filter, now).await;
            let plain_ids = matching(&mut read, &plain, now).await;
            (expansion.filter, plain_ids, expanded_ids)
        });
        prop_assert!(
            plain_ids.is_subset(&expanded_ids),
            "query {query:?}\nplain {plain_ids:?}\nexpanded {expanded_ids:?}\nfilter {:?}",
            filter
        );
    }
}
