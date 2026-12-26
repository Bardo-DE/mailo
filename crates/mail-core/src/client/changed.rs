//! What moved in the store, and what a value or a listener reads of it.
//!
//! A commit says what it touched as [`Topics`]: which threads and accounts, and which areas.
//! The clock is not the store's: a snooze ending moves it with no commit, so it is a flag beside
//! the commit's topics ([`Changed::clock`]).

use mail_store::{Areas, Topics, Touched};
use std::collections::BTreeSet;

bitflags::bitflags! {
    /// The parts of the store, and the clock, that a listener reads: what [`Changed::touches`]
    /// asks about, and what [`crate::client::Client::moved_for`] is told when it moves.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct Watch: u16 {
        /// Conversations: their summaries, which a message's flags, labels and place change.
        const THREADS  = 1 << 0;
        /// Accounts and their identities.
        const ACCOUNTS = 1 << 1;
        /// The time: a snooze ending, a reminder coming due.
        const CLOCK    = 1 << 2;
        const FOLDERS  = 1 << 3;
        const LABELS   = 1 << 4;
        const OUTBOX   = 1 << 5;
        const DRAFTS   = 1 << 6;
        const CONTACTS = 1 << 7;
        const KEYS     = 1 << 8;
        const RULES    = 1 << 9;
        const VIEWS    = 1 << 10;
        const SETTINGS = 1 << 11;
        /// Where drafts' copies on a server stand.
        const DRAFT_COPIES = 1 << 12;
    }
}

/// The areas of the store, each as the [`Watch`] that names it.
const AREAS: [(Areas, Watch); 10] = [
    (Areas::FOLDERS, Watch::FOLDERS),
    (Areas::LABELS, Watch::LABELS),
    (Areas::OUTBOX, Watch::OUTBOX),
    (Areas::DRAFTS, Watch::DRAFTS),
    (Areas::CONTACTS, Watch::CONTACTS),
    (Areas::KEYS, Watch::KEYS),
    (Areas::RULES, Watch::RULES),
    (Areas::VIEWS, Watch::VIEWS),
    (Areas::SETTINGS, Watch::SETTINGS),
    (Areas::DRAFT_COPIES, Watch::DRAFT_COPIES),
];

/// What changed since a value was last marked: the topics of the commits heard, and whether the
/// clock moved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    pub topics: Topics,
    pub clock: bool,
}

impl Changed {
    /// Only the clock moved.
    pub fn clock() -> Changed {
        Changed {
            clock: true,
            ..Changed::default()
        }
    }

    /// Everything moved: what a listener that fell behind the commits must assume.
    pub fn everything() -> Changed {
        Changed {
            topics: Topics {
                threads: Touched::All,
                accounts: Touched::All,
                areas: Areas::all(),
            },
            clock: true,
        }
    }

    /// Whether nothing moved.
    pub fn is_empty(&self) -> bool {
        !self.clock && self.topics.is_empty()
    }

    /// Everything either of them says moved.
    #[must_use]
    pub fn and(self, other: Changed) -> Changed {
        Changed {
            topics: Topics {
                threads: union(self.topics.threads, other.topics.threads),
                accounts: union(self.topics.accounts, other.topics.accounts),
                areas: self.topics.areas | other.topics.areas,
            },
            clock: self.clock || other.clock,
        }
    }

    /// Whether any part of `watch` moved. A thread or an account that changed is a part
    /// ([`Watch::THREADS`], [`Watch::ACCOUNTS`]); a query for one thread asks
    /// `changed.topics.threads.contains(&id)` instead.
    pub fn touches(&self, watch: Watch) -> bool {
        self.moved().intersects(watch)
    }

    /// Every part that moved.
    pub fn moved(&self) -> Watch {
        let threads = (!self.topics.threads.is_empty()).then_some(Watch::THREADS);
        let accounts = (!self.topics.accounts.is_empty()).then_some(Watch::ACCOUNTS);
        let clock = self.clock.then_some(Watch::CLOCK);
        AREAS
            .iter()
            .filter(|(area, _)| self.topics.areas.intersects(*area))
            .map(|(_, watch)| *watch)
            .chain(threads)
            .chain(accounts)
            .chain(clock)
            .collect()
    }
}

impl From<Topics> for Changed {
    fn from(topics: Topics) -> Changed {
        Changed {
            topics,
            clock: false,
        }
    }
}

fn union<T: Ord>(a: Touched<T>, b: Touched<T>) -> Touched<T> {
    match (a, b) {
        (Touched::Some(a), Touched::Some(b)) => {
            Touched::Some(a.into_iter().chain(b).collect::<BTreeSet<T>>())
        }
        _ => Touched::All,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::ThreadId;

    #[test]
    fn a_commit_moves_the_parts_it_touched_and_the_clock_only_when_it_says() {
        let thread = ThreadId::generate();
        let topics = Topics {
            threads: Touched::Some(BTreeSet::from([thread])),
            accounts: Touched::default(),
            areas: Areas::LABELS | Areas::RULES,
        };
        let changed = Changed::from(topics);
        assert_eq!(
            changed.moved(),
            Watch::THREADS | Watch::LABELS | Watch::RULES
        );
        assert!(changed.touches(Watch::LABELS | Watch::CLOCK));
        assert!(!changed.touches(Watch::ACCOUNTS | Watch::CLOCK));
        assert!(Changed::clock().touches(Watch::CLOCK));
    }

    #[test]
    fn changes_heard_together_are_their_union_and_all_beats_some() {
        let (a, b) = (ThreadId::generate(), ThreadId::generate());
        let named = |thread| Changed {
            topics: Topics {
                threads: Touched::Some(BTreeSet::from([thread])),
                ..Topics::default()
            },
            clock: false,
        };
        let both = named(a).and(named(b));
        assert!(both.topics.threads.contains(&a) && both.topics.threads.contains(&b));
        assert_eq!(both.topics.threads, Touched::Some(BTreeSet::from([a, b])));
        let all = both.and(Changed::everything());
        assert_eq!(all.topics.threads, Touched::All);
        assert!(Changed::default().is_empty());
        assert!(!all.is_empty());
    }
}
