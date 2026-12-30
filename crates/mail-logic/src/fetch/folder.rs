//! A folder fetched because someone opened it. Keyed by (account, mailbox) by the caller.

use super::First;
use jiff::{SignedDuration, Timestamp};

/// How long an opened folder is left alone before opening it fetches again.
///
/// The same sixty seconds `ui::folder_open` has always used: clicking between two folders must
/// not become a fetch per click.
pub const AGAIN: SignedDuration = SignedDuration::from_secs(60);

/// Where one folder's on-demand fetch stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FolderFetch {
    /// Not fetched since the window opened.
    #[default]
    Unfetched,
    /// A fetch is running. [`First::Yes`] while none has finished since the window opened or
    /// Sync was pressed, so nothing listed means "not yet" rather than "empty".
    Fetching(First),
    /// Fetched at this time.
    Fetched { at: Timestamp },
    /// The server said no, and what it said.
    Refused(String),
}

/// What happened to the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderEvent {
    /// Someone opened it.
    Open,
    /// The fetch finished.
    Done,
    /// The fetch was refused.
    Refused(String),
    /// Sync was pressed: every folder fetches again on its next opening.
    Forget,
}

/// What the caller must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderEffect {
    Fetch,
}

impl FolderFetch {
    /// What `event` does to the folder at `now`.
    pub fn step(&self, event: FolderEvent, now: Timestamp) -> (FolderFetch, Option<FolderEffect>) {
        match (self, event) {
            (FolderFetch::Fetched { at }, FolderEvent::Open)
                if *at <= now && now.duration_since(*at) < AGAIN =>
            {
                (self.clone(), None)
            }
            (FolderFetch::Fetching(_), FolderEvent::Open) => (self.clone(), None),
            (FolderFetch::Fetched { .. }, FolderEvent::Open) => {
                (FolderFetch::Fetching(First::No), Some(FolderEffect::Fetch))
            }
            (_, FolderEvent::Open) => {
                (FolderFetch::Fetching(First::Yes), Some(FolderEffect::Fetch))
            }
            (FolderFetch::Fetching(_), FolderEvent::Done) => {
                (FolderFetch::Fetched { at: now }, None)
            }
            (FolderFetch::Fetching(_), FolderEvent::Refused(why)) => {
                (FolderFetch::Refused(why), None)
            }
            (FolderFetch::Fetched { .. }, FolderEvent::Forget) => (FolderFetch::Unfetched, None),
            _ => (self.clone(), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(second: u32) -> Timestamp {
        jiff::civil::date(2026, 10, 1)
            .at(12, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
            + SignedDuration::from_secs(second as i64)
    }

    #[test]
    fn opening_fetches_unless_fetched_a_moment_ago() {
        let fetched = FolderFetch::Fetched { at: t(0) };
        let cases = [
            (FolderFetch::Unfetched, 0, true),
            (fetched.clone(), 59, false),
            (fetched.clone(), 60, true),
            (fetched.clone(), 600, true),
            // A clock that went backwards fetches rather than trusting the future.
            (FolderFetch::Fetched { at: t(100) }, 0, true),
            (FolderFetch::Refused("no".into()), 0, true),
            (FolderFetch::Fetching(First::Yes), 0, false),
        ];
        for (from, at, fetch) in cases {
            let (to, effect) = from.step(FolderEvent::Open, t(at));
            assert_eq!(effect.is_some(), fetch, "{from:?} at {at}");
            let first = match from {
                FolderFetch::Fetched { .. } => First::No,
                _ => First::Yes,
            };
            let want = if fetch {
                FolderFetch::Fetching(first)
            } else {
                from.clone()
            };
            assert_eq!(to, want, "{from:?} at {at}");
        }
    }

    #[test]
    fn every_other_event_moves_the_folder_as_the_table_says() {
        use FolderEvent::{Done, Forget, Refused};
        use FolderFetch::{Fetched, Unfetched};
        const FETCHING: FolderFetch = FolderFetch::Fetching(First::Yes);
        let no = || Refused("no".into());
        let cases = [
            ("a fetch finishes", FETCHING, Done, Fetched { at: t(7) }),
            (
                "a fetch is refused",
                FETCHING,
                no(),
                FolderFetch::Refused("no".into()),
            ),
            ("sync was pressed", Fetched { at: t(0) }, Forget, Unfetched),
            ("done, never fetched", Unfetched, Done, Unfetched),
            ("refused, never fetched", Unfetched, no(), Unfetched),
            (
                "done, already fetched",
                Fetched { at: t(0) },
                Done,
                Fetched { at: t(0) },
            ),
            (
                "refused, already fetched",
                Fetched { at: t(0) },
                no(),
                Fetched { at: t(0) },
            ),
        ];
        for (case, from, event, to) in cases {
            assert_eq!(from.step(event, t(7)), (to, None), "{case}");
        }
    }
}
