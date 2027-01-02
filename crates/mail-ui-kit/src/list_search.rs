//! The list box, as the client is asked it.
//!
//! A search is the client's ([`mail_core::client::query::Which::Searched`]), which runs
//! [`mail_core::client::search::search_list`], the function `mailo search` calls, with the window's label
//! index, over the accounts the Space shows. So `from:`, a prefix, a phrase and `re:/…/` mean the
//! same thing in the list, in the search bar's panel and in the terminal. The rows are the
//! matches in date order, paginated like a place; above them, a strip of the few top results
//! ranked within the newest matches. An empty box is the place's own list.
//!
//! One exception, said on screen: a bare `re:/…/` narrows nothing, so it runs over the page the
//! place already has loaded ("pattern over this page") rather than over a ranked sample of all
//! mail that would look like a search and not be one.

use crate::view::{Listing, Rows, Shell};
use mail_core::client::query::{Conversations, Found, How, Which};
use mail_core::client::search::{self, Highlight, Order};
use mail_domain::AccountId;
use mail_domain::{Filter, LabelId, MessageId, On, Query, ThreadId, ThreadSummary};
use mail_logic::history::Opened;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

/// What the list pane was asked for, taken out of the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The box is empty: the place's own list.
    Place(Listing),
    /// The box has text in it.
    Search(Search),
}

/// A search, and what it needs from the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub input: String,
    /// `label:` resolves against these, as it does everywhere else in the window.
    pub labels: Vec<(String, LabelId)>,
    /// `account:` resolves against these: each account's address.
    pub accounts: Vec<(String, AccountId)>,
    /// The accounts searched: those listed.
    pub scope: mail_logic::scope::Scope,
    /// The place's own query, for a bare pattern. `None` while Drafts is selected.
    pub page: Option<Query>,
    /// The order the matches are listed in.
    pub order: Order,
    pub limit: u32,
}

impl Request {
    /// What the list asks for while `shell` is showing and `text` is the settled search, at
    /// most `limit` rows. The box itself may already hold more: the debounce decides when that
    /// is searched for, not this.
    pub fn of(shell: &Shell, text: &str, limit: u32) -> Self {
        // The place is listed as it is, bar the toggles and dates when the settled line is
        // made of them alone: those narrow it, and are the one part of the line it keeps.
        let mut place = shell.clone();
        place.search = text.to_owned();
        let narrowed = place.narrowing().is_some();
        if !narrowed {
            place.search.clear();
        }
        if text.trim().is_empty() || narrowed {
            return Self::Place(place.listing(limit));
        }
        let page = match place.listing(limit).rows {
            Rows::Threads(query)
            | Rows::Messages(query)
            | Rows::InboxMessages(query)
            | Rows::Inbox { query, .. } => {
                // A pattern matches within the place's rows, in the order the search is in.
                let sort = match shell.found_in {
                    Order::By(sort) => sort,
                    Order::Best => query.sort,
                };
                Some(Query { sort, ..query })
            }
            Rows::Drafts | Rows::Scheduled | Rows::Waiting | Rows::History(_) => None,
        };
        Self::Search(Search {
            input: text.to_owned(),
            labels: shell.labels.clone(),
            accounts: shell.accounts.clone(),
            scope: shell.listed_scope(),
            page,
            order: shell.found_in,
            limit,
        })
    }
}

/// How the list came to be what it is: the end of the search shown in the list's header says
/// where it looked (`list::searched`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Scope {
    /// Not a search: the place's list.
    #[default]
    Place,
    /// Searched: the matches in date order, under their top results.
    Searched,
    /// A bare pattern, over the rows the place had loaded: the marks show what it matched, and the
    /// header says it looked only there.
    OverPage,
    /// The pattern did not compile. The `regex` crate's own message.
    Invalid(String),
}

/// What the rows mark, and what the bar says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Marking {
    pub highlight: Highlight,
    /// The rows found by an attached file's words, each with the file's name.
    pub attached: BTreeMap<ThreadId, String>,
    pub scope: Scope,
    /// The line the store was asked, under [`Scope::Searched`]: what "Search … on the server"
    /// asks the server. Empty otherwise.
    pub line: String,
}

/// The rows, the top results above them, and how to mark both.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Listed {
    pub threads: Vec<ThreadSummary>,
    /// The "Top results" strip. Empty when nothing is searched for, when only operators were
    /// typed, and when it would repeat the first rows.
    pub top: Vec<ThreadSummary>,
    /// Which message each of [`Self::threads`] is, in the same order, when the place lists a
    /// message to a row (`Rows::Messages`). Empty when it lists conversations.
    pub messages: Vec<MessageId>,
    /// Those of the rows that came back and are on top, out of the list's order.
    pub above: Vec<On>,
    /// In History, the listing the rows were read from, with when each was opened: what its
    /// headings and times are of. `None` in every other list.
    pub opened: Option<Arc<[Opened]>>,
    pub marking: Marking,
}

impl Listed {
    /// The rows, each with what it stands for: a conversation, or one message where the place
    /// lists a message to a row.
    pub fn rows(&self) -> impl Iterator<Item = (On, &ThreadSummary)> {
        self.threads
            .iter()
            .enumerate()
            .map(|(at, row)| (On::of(row.id, self.messages.get(at).copied()), row))
    }
}

impl Request {
    /// What the place lists, when it is a query a conversation's summary can be held to; `None`
    /// for a search and for the lists a query does not make.
    pub fn filter(&self) -> Option<Filter> {
        match self {
            Request::Place(Listing {
                scope,
                rows: Rows::Threads(query) | Rows::Inbox { query, .. },
            }) => Some(scope.over(query.filter.clone())),
            _ => None,
        }
    }

    /// The order the rows are asked in; `None` for the lists a query does not make.
    pub fn order(&self) -> Option<Order> {
        match self {
            Request::Place(Listing {
                rows:
                    Rows::Threads(query)
                    | Rows::Messages(query)
                    | Rows::InboxMessages(query)
                    | Rows::Inbox { query, .. },
                ..
            }) => Some(Order::By(query.sort)),
            Request::Search(search) => Some(search.order),
            Request::Place(_) => None,
        }
    }

    /// What the client is asked for this request.
    pub fn asked(&self) -> Conversations {
        match self {
            Request::Place(listing) => Conversations {
                scope: listing.scope.clone(),
                which: match listing.rows.clone() {
                    Rows::Threads(query) => Which::Matching(query),
                    Rows::Messages(query) => Which::Singles(query),
                    Rows::InboxMessages(query) => Which::InboxSingles(query),
                    Rows::Inbox { query, returned } => Which::WithReturned { query, returned },
                    Rows::Waiting => Which::Waiting,
                    Rows::History(held) => Which::Opened(held),
                    // Not conversations: the list draws them from elsewhere.
                    Rows::Drafts | Rows::Scheduled => Which::None,
                },
            },
            Request::Search(search) => Conversations {
                scope: search.scope.clone(),
                which: Which::Searched(mail_core::client::query::Search {
                    input: search.input.clone(),
                    labels: search.labels.clone(),
                    accounts: search.accounts.clone(),
                    within: search.page.clone(),
                    order: search.order,
                    limit: search.limit,
                }),
            },
        }
    }
}

impl From<&Found> for Listed {
    /// What the client found, as the list draws it.
    fn from(found: &Found) -> Self {
        let (scope, line) = match &found.how {
            How::Listed => (Scope::Place, String::new()),
            How::Searched { line } => (Scope::Searched, line.clone()),
            How::Within => (Scope::OverPage, String::new()),
            How::Invalid(why) => (Scope::Invalid(why.clone()), String::new()),
        };
        Listed {
            threads: found.threads.clone(),
            top: found.top.clone(),
            messages: found.messages.clone(),
            above: found.above.clone(),
            opened: found.opened.clone(),
            marking: Marking {
                highlight: found.highlight.clone(),
                attached: found.attached.clone(),
                scope,
                line,
            },
        }
    }
}

/// A row's subject and snippet, marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowHit {
    pub subject: Vec<Range<usize>>,
    /// The stored snippet cut around its first match, or the stored snippet when nothing in it
    /// matched (the subject did, or the body past the snippet).
    pub snippet: String,
    pub snippet_marks: Vec<Range<usize>>,
}

/// What the row of a conversation found by the words of the attached file `name` shows: the
/// file, where the message's own text would be.
pub fn attached_hit(hit: RowHit, name: &str) -> RowHit {
    RowHit {
        snippet: mail_ui_model::copy::status::found_in_attachment(name),
        snippet_marks: Vec::new(),
        ..hit
    }
}

/// What `summary`'s row marks under `highlight`. `None` when nothing is being searched.
pub fn row_hit(summary: &ThreadSummary, highlight: &Highlight) -> Option<RowHit> {
    if highlight.is_empty() {
        return None;
    }
    let subject = highlight.ranges(&summary.subject);
    let stored = &summary.snippet;
    let snippet = match highlight.ranges(stored).first() {
        Some(first) => search::snippet(stored, first.clone()),
        None => stored.clone(),
    };
    let snippet_marks = highlight.ranges(&snippet);
    Some(RowHit {
        subject,
        snippet,
        snippet_marks,
    })
}
