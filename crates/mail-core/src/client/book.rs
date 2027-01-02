//! What a window is told of the address book's groups and people, as the client says it: who a group
//! stands for, how each of its members reads, what adding a sender came to, and why a change was
//! not made.
//!
//! Each is what a call on the client returns in place of the core's value of the same name, which
//! also holds the core's own errors and so is not a caller's to name.

use crate::client::CallError;
use mail_logic::editor::Person;
use mail_store::contact::{Card, GroupId};

/// Who a group stands for now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Expanded {
    /// Everyone it names, in its order, each address once.
    pub people: Vec<Person>,
    /// Its members that name nobody known here, as written.
    pub unresolved: Vec<String>,
}

/// A group the composer offers, expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub id: GroupId,
    pub name: String,
    pub expanded: Expanded,
}

impl From<crate::contacts::groups::Offer> for Offer {
    fn from(offer: crate::contacts::groups::Offer) -> Self {
        Offer {
            id: offer.id,
            name: offer.name,
            expanded: Expanded {
                people: offer.expanded.people,
                unresolved: offer.expanded.unresolved,
            },
        }
    }
}

/// How one member of a group reads: who it names, or itself when it names nobody known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Labelled {
    /// The member names nobody known.
    NotFound,
    /// It names one person, with a name of their own.
    Named(Person),
    /// It names these addresses (one nameless person, or several).
    Addresses(Vec<String>),
}

impl From<crate::contacts::groups::Labelled> for Labelled {
    fn from(labelled: crate::contacts::groups::Labelled) -> Self {
        use crate::contacts::groups::Labelled as Core;
        match labelled {
            Core::NotFound => Labelled::NotFound,
            Core::Named(person) => Labelled::Named(person),
            Core::Addresses(addresses) => Labelled::Addresses(addresses),
        }
    }
}

/// Why a change to a group was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupError {
    /// A group needs a name.
    NoName,
    /// There is no such group any more.
    Gone,
    /// A synced group is its address book's to delete.
    InBook { name: String },
    /// The address book is only read.
    ReadOnly { name: String },
    /// Anything else.
    Other(CallError),
}

impl From<crate::contacts::groups::GroupError> for GroupError {
    fn from(error: crate::contacts::groups::GroupError) -> Self {
        use crate::contacts::groups::GroupError as Core;
        match error {
            Core::NoName => GroupError::NoName,
            Core::Gone => GroupError::Gone,
            Core::InBook { name } => GroupError::InBook { name },
            Core::ReadOnly { name } => GroupError::ReadOnly { name },
            Core::Core(other) => GroupError::Other(other.into()),
        }
    }
}

/// Why a change to a card was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonError {
    /// A card needs a name or an address.
    Empty,
    /// What was typed for an address is not one.
    BadAddress(String),
    /// There is no such card any more.
    Gone,
    /// A synced card is its address book's to delete.
    InBook { name: String },
    /// The address book is only read.
    ReadOnly { name: String },
    /// Anything else.
    Other(CallError),
}

impl From<crate::contacts::people::PersonError> for PersonError {
    fn from(error: crate::contacts::people::PersonError) -> Self {
        use crate::contacts::people::PersonError as Core;
        match error {
            Core::Empty => PersonError::Empty,
            Core::BadAddress(typed) => PersonError::BadAddress(typed),
            Core::Gone => PersonError::Gone,
            Core::InBook { name } => PersonError::InBook { name },
            Core::ReadOnly { name } => PersonError::ReadOnly { name },
            Core::Core(other) => PersonError::Other(other.into()),
        }
    }
}

/// What Add to Contacts came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    /// A new card, for a sender nobody's card listed.
    New(Card),
    /// The card that already lists the sender, left as it was.
    Already(Card),
}

impl From<crate::contacts::people::Added> for Added {
    fn from(added: crate::contacts::people::Added) -> Self {
        use crate::contacts::people::Added as Core;
        match added {
            Core::New(card) => Added::New(card),
            Core::Already(card) => Added::Already(card),
        }
    }
}

/// Why cards were not merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeError {
    /// A merge takes two cards or more.
    Fewer,
    /// One of them is not there any more.
    Gone,
    /// One of them is in an address book that is only read.
    ReadOnly { name: String },
    /// Anything else.
    Other(CallError),
}

impl From<crate::contacts::merge::MergeError> for MergeError {
    fn from(error: crate::contacts::merge::MergeError) -> Self {
        use crate::contacts::merge::MergeError as Core;
        match error {
            Core::Fewer => MergeError::Fewer,
            Core::Gone => MergeError::Gone,
            Core::ReadOnly { name } => MergeError::ReadOnly { name },
            Core::Core(other) => MergeError::Other(other.into()),
        }
    }
}
