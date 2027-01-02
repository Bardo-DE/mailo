//! What the pipeline asks of an index, behind a trait this crate owns.
//!
//! The real answers are the store's `terms_with_prefix`, `threads` and `top_hits`, which
//! `mail-core` puts behind this trait (`StoreSource`). [`Source`] is the seam so a test can
//! assert against terms and scores it chose, which a real index would not give it on demand.

use jiff::Timestamp;
use mail_domain::{Filter, PageReq, Sort, ThreadId, ThreadSummary};

use mail_domain::Term;

/// Where prefix expansion, the date-ordered list and the top hits come from.
///
/// Two implementations are swapped here: the real store (through `mail-core`'s `StoreSource`), and
/// a fake the tests build with the terms and scores they want to assert about. The pipeline takes
/// a `&mut impl Source` for that reason: an answer is an await on whatever the source reads from,
/// which a real one holds a transaction for.
pub trait Source: Send {
    /// Vocabulary entries whose text starts with `prefix`, most frequent first is the caller's
    /// job. `prefix` is already folded with `search_tokens`.
    fn terms_with_prefix(
        &mut self,
        prefix: &str,
        limit: usize,
    ) -> impl Future<Output = Vec<Term>> + Send;

    /// One page of the threads matching `filter`, in the order `sort` says: what a place lists, and
    /// what a search lists under its top results. Cheap, because it is paginated and never scores.
    fn listed(
        &mut self,
        filter: &Filter,
        sort: Sort,
        page: PageReq,
        now: Timestamp,
    ) -> impl Future<Output = Vec<ThreadSummary>> + Send;

    /// The best `k` of `window` by full-text relevance to `filter`, best first, each with a
    /// bm25 score where higher is better.
    ///
    /// `window` is threads [`Source::listed`] already returned for `filter`: ranking what is in
    /// hand, rather than listing again, is what keeps a strip from costing a second search.
    /// Empty when the filter has no text term: there is nothing to rank by. The cost is
    /// bounded by `window`, not by how many messages a common word hits.
    fn top(
        &mut self,
        filter: &Filter,
        k: usize,
        window: &[ThreadId],
        now: Timestamp,
    ) -> impl Future<Output = Vec<(ThreadSummary, f64)>> + Send;
}

/// The first `limit` rows.
pub fn first(limit: usize) -> PageReq {
    PageReq {
        after: None,
        limit: u32::try_from(limit).unwrap_or(u32::MAX),
    }
}
