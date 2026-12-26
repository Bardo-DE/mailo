//! What a commit changed, said once it is committed.

use std::collections::BTreeSet;

use mail_domain::{AccountId, ThreadId};

bitflags::bitflags! {
    /// The parts of the store a commit touched, beyond the threads and accounts it names.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct Areas: u16 {
        const FOLDERS  = 1 << 0;
        const LABELS   = 1 << 1;
        const OUTBOX   = 1 << 2;
        const DRAFTS   = 1 << 3;
        const CONTACTS = 1 << 4;
        const KEYS     = 1 << 5;
        const RULES    = 1 << 6;
        const VIEWS    = 1 << 7;
        const SETTINGS = 1 << 8;
        /// The links between drafts and their copies on a server: apart from [`Areas::DRAFTS`],
        /// as an upload finishing changes no draft.
        const DRAFT_COPIES = 1 << 9;
    }
}

/// Which rows of a kind changed: some, named, or too many to name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Touched<T: Ord> {
    Some(BTreeSet<T>),
    All,
}

impl<T: Ord> Default for Touched<T> {
    fn default() -> Self {
        Touched::Some(BTreeSet::new())
    }
}

/// Past this many ids a commit says [`Touched::All`]: a listener reloads rather than looks each up.
const NAMED_AT_MOST: usize = 512;

impl<T: Ord> Touched<T> {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        matches!(self, Touched::Some(ids) if ids.is_empty())
    }

    /// Whether `id` may have changed.
    pub fn contains(&self, id: &T) -> bool {
        match self {
            Touched::Some(ids) => ids.contains(id),
            Touched::All => true,
        }
    }

    pub(crate) fn add(&mut self, id: T) {
        if let Touched::Some(ids) = self {
            if ids.len() < NAMED_AT_MOST {
                ids.insert(id);
            } else {
                *self = Touched::All;
            }
        }
    }

    pub(crate) fn add_all(&mut self) {
        *self = Touched::All;
    }
}

/// Everything one commit changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topics {
    pub threads: Touched<ThreadId>,
    pub accounts: Touched<AccountId>,
    pub areas: Areas,
}

impl Topics {
    /// Anything at all: what another process's commit is told as, since what it touched cannot
    /// be named here.
    pub fn everything() -> Topics {
        Topics {
            threads: Touched::All,
            accounts: Touched::All,
            areas: Areas::all(),
        }
    }

    /// Whether the commit changed nothing a listener could see.
    pub fn is_empty(&self) -> bool {
        self.threads.is_empty() && self.accounts.is_empty() && self.areas.is_empty()
    }
}

/// How many commits have changed something since the store was opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Generation(pub u64);
