//! The order a search's rows come in.

use mail_domain::{PageReq, Property, Sort, SortDir};

/// Mail's own order, until another is chosen.
pub const NEWEST_FIRST: Sort = Sort {
    property: Property::Date,
    dir: SortDir::Desc,
};

/// How a list of matches is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// By something every conversation has, as a place is.
    By(Sort),
    /// The best matches of the newest [`super::NEWEST_POOL`] first, by the words searched for, and
    /// what is older after them, newest first. Operators alone match nothing better than anything
    /// else, so under them this is newest first.
    Best,
}

impl Default for Order {
    fn default() -> Self {
        Order::By(NEWEST_FIRST)
    }
}

/// The rows a search is asked for: which page, in which order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub order: Order,
    pub page: PageReq,
}

impl From<PageReq> for Ask {
    /// The page of the matches newest first.
    fn from(page: PageReq) -> Self {
        Ask {
            order: Order::default(),
            page,
        }
    }
}
