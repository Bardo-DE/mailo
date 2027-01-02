//! Conversations, by each way mail can be asked for: matching a query, searched for, waiting on
//! a reply, opened before.
//!
//! A search is [`mail_logic::search::search_list`], the function `mailo search` calls, over the
//! accounts asked for. So `from:`, a prefix, a phrase and `re:/…/` mean the same thing to every
//! caller. A bare `re:/…/` narrows nothing, so it is run over the conversations of the query it
//! is asked within ([`How::Within`]) rather than over a ranked sample of all mail that would look
//! like a search and not be one.

use crate::client::{Changed, ClientError, Query as Asked, Watch};
use crate::search::StoreSource;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::Term;
use mail_domain::{
    Filter, LabelId, MessageId, On, PageReq, Property, Query, Sort, SortDir, ThreadId,
    ThreadSummary,
};
use mail_logic::history::Opened;
use mail_logic::scope::Scope;
use mail_logic::search::{self, Highlight, Source};
use mail_store::Read;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Some conversations of the accounts in `scope`, and of no other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversations {
    pub scope: Scope,
    pub which: Which,
}

/// Which conversations of a [`Conversations`]' accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    /// The ones `Query` matches, in its order and to its depth.
    Matching(Query),
    /// The messages `Query` matches, each a row of its own with the conversation it is of
    /// ([`crate::single::listed`]).
    Singles(Query),
    /// The ones `query` matches, under those that came back: the ones `returned` fits whose
    /// follow-up reminder did with no reply, and the ones `query` matches whose snooze ended and
    /// has not been seen. A query in any order but newest first has only the reminders on top.
    WithReturned { query: Query, returned: Filter },
    /// [`Which::Singles`] of the inbox: the newest message of each conversation back from its
    /// snooze on top, while the query lists newest first.
    InboxSingles(Query),
    /// The ones waiting on a reply.
    Waiting,
    /// Every one opened, newest first: the listing held, in its order ([`Found::opened`] of an
    /// earlier answer), or with none held, the store's as it stands.
    Opened(Option<Arc<[Opened]>>),
    /// The ones a search line finds.
    Searched(Search),
    /// None: what no query can list (drafts are not conversations).
    None,
}

/// A search line, and what it is read against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub input: String,
    /// What `label:` resolves against.
    pub labels: Vec<(String, LabelId)>,
    /// What `account:` resolves against: each account's address.
    pub accounts: Vec<(String, AccountId)>,
    /// What a bare pattern is run within. `None` when there is nothing to run it within.
    pub within: Option<Query>,
    /// The order the matches are listed in.
    pub order: search::Order,
    pub limit: u32,
}

/// The conversations found, and how.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Found {
    pub threads: Vec<ThreadSummary>,
    /// Which message each of [`Self::threads`] is, in the same order, when the rows are
    /// messages ([`Which::Singles`]). Empty when they are conversations.
    pub messages: Vec<MessageId>,
    /// Those of the rows that came back and are on top, out of the list's order.
    pub above: Vec<On>,
    /// For [`Which::Opened`]: the listing the rows were read from, with when each was opened.
    /// `None` for every other list.
    pub opened: Option<Arc<[Opened]>>,
    /// For a search: the few best matches among the newest. Empty when nothing was searched
    /// for, when only operators were given, and when it would repeat the first conversations.
    pub top: Vec<ThreadSummary>,
    /// What a search's words, phrases and pattern match, to mark.
    pub highlight: Highlight,
    /// For a search: the conversations of [`Self::threads`] that a word was found for only in
    /// an attached file, each with the file's name.
    pub attached: BTreeMap<ThreadId, String>,
    pub how: How,
}

/// How [`Found`] came to be.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum How {
    /// Listed: nothing was searched for.
    #[default]
    Listed,
    /// Searched for: the matches in date order, under the best of them. `line` is what the
    /// store was asked, which a server can be asked too.
    Searched { line: String },
    /// A bare pattern, run within the conversations of the query it was asked within.
    Within,
    /// The search could not be read: the reason, in the parser's words.
    Invalid(String),
}

impl Asked for Conversations {
    type Output = Found;

    /// The clock too: a snoozed conversation comes back, and a reminder comes due, as time
    /// passes. And everything a search reads: its labels, and the index of what was opened.
    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::THREADS | Watch::LABELS | Watch::CLOCK)
    }

    async fn run(&self, read: &mut Read, now: Timestamp) -> Result<Found, ClientError> {
        let listed = |threads| Found {
            threads,
            ..Found::default()
        };
        let scope = &self.scope;
        Ok(match &self.which {
            Which::Matching(query) => listed(matching(read, scope, query, now).await?),
            Which::Singles(query) => {
                let query = over(scope, query);
                let (threads, messages) = crate::single::listed(read, &query, now)
                    .await?
                    .items
                    .into_iter()
                    .map(|single| (single.summary, single.message))
                    .unzip();
                Found {
                    threads,
                    messages,
                    ..Found::default()
                }
            }
            Which::WithReturned { query, returned } => {
                let returned = scope.over(returned.clone());
                let reminded = crate::follow_up::returned(read, &returned, now).await;
                let woken = if newest_first(query) {
                    crate::snooze::back(read, &over(scope, query), now).await?
                } else {
                    Vec::new()
                };
                let top = mail_logic::follow_up::came_back(reminded, woken);
                let above = top.iter().map(|row| On::Conversation(row.id)).collect();
                Found {
                    threads: mail_logic::follow_up::on_top(
                        top,
                        matching(read, scope, query, now).await?,
                    ),
                    above,
                    ..Found::default()
                }
            }
            Which::InboxSingles(query) => {
                let query = over(scope, query);
                let top = if newest_first(&query) {
                    crate::single::back(read, &query, now).await?
                } else {
                    Vec::new()
                };
                let above: Vec<On> = top
                    .iter()
                    .map(|single| On::Message(single.summary.id, single.message))
                    .collect();
                let moved: Vec<MessageId> = top.iter().map(|single| single.message).collect();
                let rest = crate::single::listed(read, &query, now).await?.items;
                let (threads, messages) = top
                    .into_iter()
                    .chain(
                        rest.into_iter()
                            .filter(|single| !moved.contains(&single.message)),
                    )
                    .map(|single| (single.summary, single.message))
                    .unzip();
                Found {
                    threads,
                    messages,
                    above,
                    ..Found::default()
                }
            }
            Which::Waiting => {
                let every = scope.over(Filter::All);
                listed(crate::follow_up::waiting(read, &every, now).await)
            }
            Which::Opened(held) => {
                let every = scope.over(Filter::All);
                let listing = crate::history::listed(read, held.as_ref(), &every, now).await?;
                Found {
                    threads: listing.threads,
                    opened: Some(listing.taken),
                    ..Found::default()
                }
            }
            Which::Searched(search) => searched(read, scope, search, now).await?,
            Which::None => Found::default(),
        })
    }
}

/// Whether `query` lists the newest first, the one order that what came back is put on top of.
fn newest_first(query: &Query) -> bool {
    query.sort.property == Property::Date && query.sort.dir == SortDir::Desc
}

/// `query`, over the accounts of `scope`.
pub(super) fn over(scope: &Scope, query: &Query) -> Query {
    Query {
        filter: scope.over(query.filter.clone()),
        ..query.clone()
    }
}

async fn matching(
    read: &mut Read,
    scope: &Scope,
    query: &Query,
    now: Timestamp,
) -> Result<Vec<ThreadSummary>, ClientError> {
    Ok(crate::read::threads(read, &over(scope, query), now)
        .await?
        .items)
}

async fn searched(
    read: &mut Read,
    scope: &Scope,
    search: &Search,
    now: Timestamp,
) -> Result<Found, ClientError> {
    let label = mail_logic::query::Known {
        labels: &search.labels,
        accounts: &search.accounts,
    };
    let highlight =
        match search::list_highlight(&search.input, &jiff::tz::TimeZone::system(), &label) {
            Ok(highlight) => highlight,
            Err(why) => return Ok(invalid(why.to_string())),
        };
    // Nothing but a pattern: no operator, no word, no phrase to narrow the candidates with.
    let bare = highlight.pattern.is_some()
        && search::extract(&search.input).is_ok_and(|extracted| extracted.rest.trim().is_empty());
    if bare && let Some(within) = &search.within {
        let threads = matching(read, scope, within, now).await?;
        let threads = match &highlight.pattern {
            Some(pattern) => threads
                .into_iter()
                .filter(|summary| search::regex_hits(pattern, &summary.subject, &summary.snippet))
                .collect(),
            None => threads,
        };
        return Ok(Found {
            threads,
            messages: Vec::new(),
            above: Vec::new(),
            opened: None,
            top: Vec::new(),
            highlight,
            attached: BTreeMap::new(),
            how: How::Within,
        });
    }
    let mut scoped = Scoped { read, scope };
    let searched = match search::search_list(
        &search.input,
        &mut scoped,
        &search::Affinity::default(),
        &jiff::tz::TimeZone::system(),
        &label,
        search::Ask {
            order: search.order,
            page: search::first(usize::try_from(search.limit).unwrap_or(usize::MAX)),
        },
        now,
    )
    .await
    {
        Ok(searched) => searched,
        Err(why) => return Ok(invalid(why.to_string())),
    };
    let window: Vec<ThreadId> = searched.rows.iter().map(|row| row.id).collect();
    let attached = crate::attachment_words::found_in(read, &searched.prepared.filter, &window)
        .await?
        .into_iter()
        .collect();
    Ok(Found {
        attached,
        top: searched.top_results(),
        threads: searched.rows,
        messages: Vec::new(),
        above: Vec::new(),
        opened: None,
        highlight,
        how: How::Searched {
            line: search.input.clone(),
        },
    })
}

fn invalid(why: String) -> Found {
    Found {
        how: How::Invalid(why),
        ..Found::default()
    }
}

/// The snapshot, narrowed to the accounts asked for.
///
/// `search_list` has no account in its signature, and should not: the terminal searches every
/// account. The narrowing is applied here, to both calls that return conversations, so it is
/// the same `And(accounts, ...)` a query over them is.
struct Scoped<'a> {
    read: &'a mut Read,
    scope: &'a Scope,
}

impl Scoped<'_> {
    fn narrow(&self, filter: &Filter) -> Filter {
        self.scope.over(filter.clone())
    }
}

impl Source for Scoped<'_> {
    async fn terms_with_prefix(&mut self, prefix: &str, limit: usize) -> Vec<Term> {
        StoreSource(&mut *self.read)
            .terms_with_prefix(prefix, limit)
            .await
    }

    async fn listed(
        &mut self,
        filter: &Filter,
        sort: Sort,
        page: PageReq,
        now: Timestamp,
    ) -> Vec<ThreadSummary> {
        let narrowed = self.narrow(filter);
        StoreSource(&mut *self.read)
            .listed(&narrowed, sort, page, now)
            .await
    }

    async fn top(
        &mut self,
        filter: &Filter,
        k: usize,
        window: &[ThreadId],
        now: Timestamp,
    ) -> Vec<(ThreadSummary, f64)> {
        let narrowed = self.narrow(filter);
        StoreSource(&mut *self.read)
            .top(&narrowed, k, window, now)
            .await
    }
}

#[cfg(test)]
mod tests;
