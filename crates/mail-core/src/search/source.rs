//! The store behind the search pipeline's [`Source`] seam.
//!
//! The pipeline itself is `mail_logic::search`, which asks an index through the trait and knows
//! no store. This is the index that answers with the real one.

use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::{Filter, PageReq, Property, Query, Sort, SortDir, Term, ThreadId, ThreadSummary};
use mail_logic::search::Source;
use mail_store::Reads;

/// A transaction, as the thing a search asks for terms, a page of matches and top hits.
///
/// A store error is an empty answer and a line in the log: a search box that fails because the
/// store missed a row is worse than one that shows nothing.
pub struct StoreSource<'a, R>(pub &'a mut R);

impl<R> std::fmt::Debug for StoreSource<'_, R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreSource").finish_non_exhaustive()
    }
}

impl<R: Reads + Send> Source for StoreSource<'_, R> {
    async fn terms_with_prefix(&mut self, prefix: &str, limit: usize) -> Vec<Term> {
        // Every account's vocabulary, on purpose: a term that lives on another account still
        // has to pass the account filter on the results. A store error is an empty suggestion
        // list, and the word falls back to matching as typed.
        mail_store::search::terms_with_prefix(&mut *self.0, prefix, limit)
            .await
            .or_log_default("search: the store could not suggest terms")
    }

    async fn listed(
        &mut self,
        filter: &Filter,
        page: PageReq,
        now: Timestamp,
    ) -> Vec<ThreadSummary> {
        let query = Query {
            filter: filter.clone(),
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page,
        };
        // A search box that panics because the store missed a row is worse than an empty
        // list. The error goes to the log; here there is nothing to show.
        crate::read::threads(&mut *self.0, &query, now)
            .await
            .map(|page| page.items)
            .or_log_default("search: the store could not list the matches")
    }

    async fn top(
        &mut self,
        filter: &Filter,
        k: usize,
        window: &[ThreadId],
        _now: Timestamp,
    ) -> Vec<(ThreadSummary, f64)> {
        ranked(&mut *self.0, filter, k, window)
            .await
            .or_log_default("search: the store could not rank the matches")
    }
}

/// The best `k` of `window` for `filter`, as summaries with their scores, best first.
async fn ranked(
    reads: &mut impl Reads,
    filter: &Filter,
    k: usize,
    window: &[ThreadId],
) -> Result<Vec<(ThreadSummary, f64)>, mail_store::StoreError> {
    let (rows, scores): (Vec<_>, Vec<f64>) = mail_store::search::top_hits(reads, filter, k, window)
        .await?
        .into_iter()
        .unzip();
    let summaries = crate::read::summaries(reads, rows).await?;
    Ok(summaries.into_iter().zip(scores).collect())
}
