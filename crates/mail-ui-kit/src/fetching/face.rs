//! What the message list says when it has nothing to list.
//!
//! A function of the links, and of the open folder's own fetch, not stored state: "still
//! fetching" and "cannot connect" are both an empty list, and which one it is decides whether the
//! person waits or acts.

use super::need::Need;
use crate::view::Nothing;
use mail_core::client::fetch::{First, FolderFetch, Link, Pause};
use mail_logic::fetch::{REASON_AT_MOST, said};

/// Whether the list has any rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HasRows {
    Yes,
    No,
}

/// What the list pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListFace {
    /// The rows.
    Rows,
    /// Nothing yet, because nothing has been fetched yet.
    FirstSync,
    /// A folder with no mail in it.
    Empty,
    /// A search that matched nothing, with the words.
    NoMatch(String),
    /// The quick filter's toggles left nothing.
    Filtered,
    /// No account has been added.
    NoAccount,
    /// Nothing, and the reason is that no account can be reached.
    CannotLoad(Problem),
    /// Nothing yet, because the folder shown is being fetched for the first time.
    FolderLoading,
    /// Nothing, because the folder shown could not be fetched, and why.
    FolderRefused(String),
}

/// Why accounts cannot be reached, worst first when ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Problem {
    Unreachable,
    Broken,
    SignIn,
    Allow,
}

impl Problem {
    /// What the pane says under the title when nothing can be loaded: what is wrong and what,
    /// if anything, to do about it. `account` is the one a sign-in is asked for, and `why` is
    /// what a stopped account was told ([`broken_why`]).
    pub fn description(self, account: &str, why: Option<&str>) -> String {
        match self {
            Problem::Unreachable => "Can\u{2019}t reach the server. Retrying.".to_owned(),
            Problem::Broken => {
                let said = "Something is wrong with this account. Check its settings.";
                why.map_or_else(|| said.to_owned(), |why| format!("{said} {why}."))
            }
            Problem::SignIn | Problem::Allow => {
                format!("Sign in to {account} again to load mail.")
            }
        }
    }

    /// What the person is to give, when that is the problem: the pane offers it as a button.
    pub fn need(self) -> Option<Need> {
        match self {
            Problem::SignIn => Some(Need::SignIn),
            Problem::Allow => Some(Need::Allow),
            Problem::Unreachable | Problem::Broken => None,
        }
    }
}

/// What the list pane shows, given its rows, the links of the accounts in scope, why it is
/// empty if it is, and where the fetch of the folder shown stands, when a folder is shown.
pub fn list_face(
    has_rows: HasRows,
    links: &[&Link],
    nothing: &Nothing,
    folder: Option<&FolderFetch>,
) -> ListFace {
    match (has_rows, nothing) {
        (HasRows::Yes, _) => ListFace::Rows,
        (HasRows::No, Nothing::NoAccount) => ListFace::NoAccount,
        (HasRows::No, Nothing::NoMatch(words)) => ListFace::NoMatch(words.clone()),
        // A first sync still filling the folder has not yet said what the filter leaves: the
        // filter's empty list is the truth only once the mail has come.
        (HasRows::No, Nothing::Filtered) => {
            if links.iter().any(|link| still_filling(link)) {
                ListFace::FirstSync
            } else {
                ListFace::Filtered
            }
        }
        (HasRows::No, Nothing::EmptyFolder) => {
            if links.iter().any(|link| still_filling(link)) {
                ListFace::FirstSync
            } else {
                cannot_load(links).map_or_else(|| folder_face(folder), ListFace::CannotLoad)
            }
        }
    }
}

/// What a folder with nothing listed says of its own fetch. One refused with nothing said was
/// cancelled, and is fetched at its next opening.
fn folder_face(folder: Option<&FolderFetch>) -> ListFace {
    match folder {
        Some(FolderFetch::Fetching(First::Yes)) => ListFace::FolderLoading,
        Some(FolderFetch::Refused(why)) => {
            said(why, REASON_AT_MOST).map_or(ListFace::Empty, ListFace::FolderRefused)
        }
        _ => ListFace::Empty,
    }
}

/// What the first stopped account among `links` was told, fit to show.
pub fn broken_why(links: &[&Link]) -> Option<String> {
    links
        .iter()
        .filter(|link| problem(link) == Some(Problem::Broken))
        .find_map(|link| link.reason())
}

fn still_filling(link: &Link) -> bool {
    matches!(
        link,
        Link::Fresh
            | Link::Syncing {
                first: First::Yes,
                ..
            }
    )
}

/// The worst problem, when every link has one.
fn cannot_load(links: &[&Link]) -> Option<Problem> {
    links
        .iter()
        .map(|link| problem(link))
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .max()
}

fn problem(link: &Link) -> Option<Problem> {
    match link {
        Link::NeedsSignIn { .. } => Some(Problem::SignIn),
        Link::NeedsAllow { .. } => Some(Problem::Allow),
        Link::Broken { .. } => Some(Problem::Broken),
        Link::Waiting {
            why: Pause::Unreachable,
            ..
        } => Some(Problem::Unreachable),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::client::fetch::{Live, Step};

    fn t() -> jiff::Timestamp {
        jiff::civil::date(2026, 10, 1)
            .at(12, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
    }

    fn current() -> Link {
        Link::Current {
            at: t(),
            trouble: vec![],
            live: Live::Polling,
        }
    }

    fn syncing(first: First) -> Link {
        Link::Syncing {
            first,
            step: Step::Folders,
            count: None,
            after: Box::new(Link::Fresh),
        }
    }

    fn signin() -> Link {
        Link::NeedsSignIn {
            why: "x".into(),
            first: First::No,
        }
    }

    fn broken() -> Link {
        Link::Broken {
            why: "x".into(),
            first: First::No,
        }
    }

    fn offline() -> Link {
        Link::Waiting {
            until: t(),
            why: Pause::Unreachable,
            failures: 1,
            first: First::No,
        }
    }

    fn face(links: &[Link]) -> ListFace {
        let refs: Vec<&Link> = links.iter().collect();
        list_face(HasRows::No, &refs, &Nothing::EmptyFolder, None)
    }

    #[test]
    fn rows_always_win() {
        for link in [Link::Fresh, signin(), broken(), offline()] {
            for nothing in [
                Nothing::NoAccount,
                Nothing::NoMatch("a".into()),
                Nothing::EmptyFolder,
            ] {
                assert_eq!(
                    list_face(HasRows::Yes, &[&link], &nothing, None),
                    ListFace::Rows
                );
            }
        }
    }

    #[test]
    fn search_and_setup_come_before_fetching() {
        let fresh = Link::Fresh;
        assert_eq!(
            list_face(HasRows::No, &[&fresh], &Nothing::NoAccount, None),
            ListFace::NoAccount
        );
        assert_eq!(
            list_face(
                HasRows::No,
                &[&fresh],
                &Nothing::NoMatch("tax".into()),
                None
            ),
            ListFace::NoMatch("tax".into())
        );
    }

    #[test]
    fn a_filter_does_not_hide_the_first_sync_it_cannot_judge_yet() {
        let filling = Link::Fresh;
        assert_eq!(
            list_face(HasRows::No, &[&filling], &Nothing::Filtered, None),
            ListFace::FirstSync
        );
        let settled = current();
        assert_eq!(
            list_face(HasRows::No, &[&settled], &Nothing::Filtered, None),
            ListFace::Filtered
        );
    }

    #[test]
    fn only_a_sign_in_is_the_persons_to_give_and_it_names_the_account() {
        let cases = [
            (
                Problem::Unreachable,
                None,
                "Can\u{2019}t reach the server. Retrying.",
            ),
            (
                Problem::Broken,
                None,
                "Something is wrong with this account. Check its settings.",
            ),
            (
                Problem::SignIn,
                Some(Need::SignIn),
                "Sign in to me@x.test again to load mail.",
            ),
            (
                Problem::Allow,
                Some(Need::Allow),
                "Sign in to me@x.test again to load mail.",
            ),
        ];
        for (problem, need, said) in cases {
            assert_eq!(problem.need(), need, "{problem:?}");
            assert_eq!(problem.description("me@x.test", None), said, "{problem:?}");
        }
    }

    /// A first fetch is not an empty folder, every account stuck is a cannot-load with the worst
    /// reason, and one healthy account (or one only throttled) makes it an empty folder.
    #[test]
    fn the_list_is_what_the_accounts_are_doing() {
        let throttled = Link::Waiting {
            until: t(),
            why: Pause::Throttled,
            failures: 1,
            first: First::No,
        };
        let cases = [
            (vec![Link::Fresh], ListFace::FirstSync),
            (vec![syncing(First::Yes)], ListFace::FirstSync),
            (vec![current(), Link::Fresh], ListFace::FirstSync),
            (vec![syncing(First::No)], ListFace::Empty),
            (vec![signin()], ListFace::CannotLoad(Problem::SignIn)),
            (vec![broken()], ListFace::CannotLoad(Problem::Broken)),
            (vec![offline()], ListFace::CannotLoad(Problem::Unreachable)),
            (
                vec![offline(), broken()],
                ListFace::CannotLoad(Problem::Broken),
            ),
            (
                vec![offline(), broken(), signin()],
                ListFace::CannotLoad(Problem::SignIn),
            ),
            (vec![current(), signin()], ListFace::Empty),
            (vec![current()], ListFace::Empty),
            (vec![], ListFace::Empty),
            (vec![throttled], ListFace::Empty),
        ];
        for (links, want) in cases {
            assert_eq!(face(&links), want, "{links:?}");
        }
    }

    #[test]
    fn a_stopped_account_says_what_it_was_told() {
        let told = Link::Broken {
            why: "IMAP is switched off".into(),
            first: First::No,
        };
        let why = broken_why(&[&current(), &told]);
        assert_eq!(why.as_deref(), Some("IMAP is switched off"));
        assert_eq!(
            Problem::Broken.description("me@x.test", why.as_deref()),
            "Something is wrong with this account. Check its settings. IMAP is switched off."
        );
    }

    /// A folder being fetched for the first time is not an empty one, one refused says why, and
    /// one fetched, or cancelled with nothing said, is empty.
    #[test]
    fn a_folder_with_nothing_listed_says_how_its_fetch_stands() {
        let cases = [
            (FolderFetch::Fetching(First::Yes), ListFace::FolderLoading),
            (FolderFetch::Fetching(First::No), ListFace::Empty),
            (
                FolderFetch::Refused("no such mailbox".into()),
                ListFace::FolderRefused("no such mailbox".into()),
            ),
            (FolderFetch::Refused(String::new()), ListFace::Empty),
            (FolderFetch::Fetched { at: t() }, ListFace::Empty),
            (FolderFetch::Unfetched, ListFace::Empty),
        ];
        for (folder, want) in cases {
            let face = list_face(
                HasRows::No,
                &[&current()],
                &Nothing::EmptyFolder,
                Some(&folder),
            );
            assert_eq!(face, want, "{folder:?}");
        }
    }
}
