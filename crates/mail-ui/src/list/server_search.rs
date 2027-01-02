//! "Search on Server", in the search shown in the list's header.
//!
//! A search lists what the client holds. Wherever a search narrows the list, the header offers
//! to ask the servers of the accounts in view that can be searched
//! (`mail_core::client::server_search`). Pressed, they are asked without the window waiting, what
//! they find is kept as headers, and the conversations they named follow the list under "Server".
//! The header has room for one icon, so that is all it is: the globe, a spinner while a server is
//! asked, and a warning sign when one could not be; its tip says how it went. What a
//! press came to is also said where it cannot be missed: a banner over the list for a server that
//! was not searched, and a toast when there was nothing more to find.
//!
//! It runs by itself only when "Search the server automatically" is on, from the effect of
//! [`use_server_search`] that sees a search settle (an effect's task is polled, a render's is
//! not), and only once per line and account. What searches is a root context, [`ServerSearcher`],
//! so a test can answer for a server.

use crate::list::css;
use dioxus::prelude::*;
use futures_util::future::BoxFuture;
use mail_core::client::Client;
use mail_core::client::survive;
use mail_domain::AccountId;
use mail_domain::ThreadId;
use mail_proto::search::Searched;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::space::Scope;
use mail_ui_model::copy;
use std::sync::Arc;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::controls::progress::model::{Progress, ProgressStyle};
use ui_components::components::controls::progress::view::ProgressIndicator;
use ui_components::components::overlays::tooltip::Tooltip;
use ui_components::motion::detail::operation::{Operation, PendingToken};
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// Search one account's server for a typed line: the signature of [`mail_core::client::server_search::search`].
pub type Search = Arc<
    dyn Fn(
            Client,
            AccountId,
            String,
            jiff::Timestamp,
        ) -> BoxFuture<'static, Result<Searched, String>>
        + Send
        + Sync,
>;

/// What searches an account's server. The server itself unless a test provided its own.
#[derive(Clone)]
pub struct ServerSearcher(pub Search);

impl std::fmt::Debug for ServerSearcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServerSearcher")
    }
}

impl ServerSearcher {
    /// The server, through [`mail_core::client::server_search::search`].
    #[cfg(not(any(test, feature = "testing")))]
    fn server() -> Self {
        Self(Arc::new(|client, account, input: String, _now| {
            Box::pin(async move {
                client
                    .net()
                    .search_server(account, &input)
                    .await
                    .map_err(mail_ui_kit::remedy::told)
            })
        }))
    }

    /// Not in a test: the real search reads the keyring and opens a socket, and a test that
    /// forgot to provide its own must fail in words rather than reach either.
    #[cfg(any(test, feature = "testing"))]
    fn server() -> Self {
        Self(Arc::new(|_, _, input: String, _| {
            Box::pin(async move {
                Err(format!(
                    "a test searched the server for {input:?} without providing a ServerSearcher"
                ))
            })
        }))
    }
}

/// One account's server asked for one line, and how that went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub input: String,
    pub account: AccountId,
    pub how: How,
    pub answer: Answer,
}

/// Who asked: what a person asked for and did not get is put in front of them, and what was asked
/// by itself is left to the globe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Pressed,
    ByItself,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Running,
    /// The conversations the server named, newest first; how many of their messages this search
    /// brought; how many more the server matched.
    Found {
        threads: Vec<ThreadId>,
        fetched: usize,
        more: u64,
    },
    /// Not asked: what the server cannot be asked faithfully.
    Unsaid(String),
    Failed(String),
}

/// The answer for `input` on `account`, if it was asked.
pub fn answer_for<'a>(asked: &'a [Asked], input: &str, account: AccountId) -> Option<&'a Answer> {
    asked
        .iter()
        .find(|a| a.input == input && a.account == account)
        .map(|a| &a.answer)
}

/// Every conversation the servers of the accounts in `scope` named for `input`, newest first,
/// less those in `listed`.
pub fn found_threads(
    asked: &[Asked],
    scope: &Scope,
    input: &str,
    listed: &[ThreadId],
) -> Vec<ThreadId> {
    let mut out: Vec<ThreadId> = Vec::new();
    for a in asked
        .iter()
        .filter(|a| a.input == input && scope.shows(a.account.clone()))
    {
        if let Answer::Found { threads, .. } = &a.answer {
            for thread in threads {
                if !listed.contains(thread) && !out.contains(thread) {
                    out.push(*thread);
                }
            }
        }
    }
    out
}

/// How the servers' search for a line went, all accounts together: what the globe's tip says.
/// `brought` is how many conversations they named that the list does not already hold. `None`
/// before any was asked.
pub fn outcome(answers: &[&Answer], brought: usize) -> Option<String> {
    if answers.is_empty() {
        return None;
    }
    if answers.contains(&&Answer::Running) {
        return Some(copy::status::SEARCHING_SERVER.to_owned());
    }
    let more: u64 = answers
        .iter()
        .map(|answer| match answer {
            Answer::Found { more, .. } => *more,
            Answer::Running | Answer::Unsaid(_) | Answer::Failed(_) => 0,
        })
        .sum();
    Some(match (brought, more) {
        (0, 0) if answers.iter().any(|answer| answer.is_refused()) => {
            copy::status::SERVER_NOT_SEARCHED.to_owned()
        }
        (0, 0) => copy::status::NOTHING_MORE_ON_SERVER.to_owned(),
        _ => copy::status::found_on_server(brought, more),
    })
}

impl Answer {
    /// Whether the server was not searched.
    fn is_refused(&self) -> bool {
        match self {
            Answer::Unsaid(_) | Answer::Failed(_) => true,
            Answer::Running | Answer::Found { .. } => false,
        }
    }
}

/// Ask `account`'s server for `input`, in a task of the window's, and put its answer in `asked`.
///
/// From a press, or from [`use_server_search`]'s effect: never from a render.
pub fn start(mut asked: Signal<Vec<Asked>>, input: String, account: AccountId, how: How) {
    if matches!(
        answer_for(&asked.peek(), &input, account.clone()),
        Some(Answer::Running)
    ) {
        return;
    }
    {
        let mut write = asked.write();
        write.retain(|a| !(a.input == input && a.account == account));
        write.push(Asked {
            input: input.clone(),
            account: account.clone(),
            how,
            answer: Answer::Running,
        });
    }
    let search = try_consume_context::<ServerSearcher>().unwrap_or_else(ServerSearcher::server);
    let client = mail_ui_kit::live::client();
    let searched_for = account.clone();
    spawn(async move {
        let searching = (search.0)(
            client.clone(),
            searched_for,
            input.clone(),
            jiff::Timestamp::now(),
        );
        let done = survive("searching the server", searching).await;
        let answer = match done {
            Some(Ok(Searched::Unsaid(unsaid))) => Answer::Unsaid(unsaid.to_string()),
            Some(Ok(Searched::Found(hits))) => {
                let mut threads: Vec<ThreadId> = Vec::new();
                for message in &hits.messages {
                    // A message the client cannot read names no conversation to list.
                    if let Ok(m) = client.stored().message(*message).await
                        && !threads.contains(&m.thread)
                    {
                        threads.push(m.thread);
                    }
                }
                Answer::Found {
                    threads,
                    fetched: hits.fetched,
                    more: hits.more,
                }
            }
            Some(Err(why)) => Answer::Failed(why),
            None => Answer::Failed(format!(
                "Server search stopped: {}",
                copy::errors::BROKE_OFF
            )),
        };
        if let Some(entry) = asked
            .write()
            .iter_mut()
            .find(|a| a.input == input && a.account == account)
        {
            entry.answer = answer;
        }
    });
}

/// Automatically, where the user turned it on, or where the line names a category only the
/// server can say: ask each of `accounts` for `input`, once per line and account. Called by the
/// list whether or not the header shows the search, so a line settled under the panel is asked
/// as it is when shown.
pub fn use_server_search(input: &str, accounts: &[(AccountId, String)], asked: Signal<Vec<Asked>>) {
    let settings = mail_ui_kit::prefs::use_settings();
    let automatic = use_memo(move || {
        mail_core::client::server_search::Automatic::from(
            settings.read().search.server_automatically,
        )
    });
    use_effect(use_reactive(
        (&input.to_owned(), &accounts.to_vec()),
        move |(wanted, everyone)| {
            // A category is only the server's to say, so a line that names one is asked at once.
            if automatic() != mail_core::client::server_search::Automatic::On
                && !mail_core::client::server_search::needs_server(&wanted)
            {
                return;
            }
            for (account, _) in &everyone {
                if answer_for(&asked.peek(), &wanted, account.clone()).is_none() {
                    start(asked, wanted.clone(), account.clone(), How::ByItself);
                }
            }
        },
    ));
}

/// The search header's server part: the globe that asks the servers of the accounts in view, a
/// spinner in its place while one is asked. Its tip says how it went ([`outcome`]).
#[component]
pub fn ServerStrip(
    /// The settled search line.
    input: String,
    /// The accounts in view that have a server, with their addresses.
    accounts: Vec<(AccountId, String)>,
    asked: Signal<Vec<Asked>>,
    /// The conversations the servers named for the line that the list does not hold.
    hits: Memo<Vec<ThreadId>>,
) -> Element {
    // The line a press asked for, until it is answered.
    let mut pressed = use_signal(|| None::<String>);
    use_effect(use_reactive(
        (&input, &accounts),
        move |(line, accounts)| {
            if pressed().as_ref() != Some(&line) {
                return;
            }
            let asked = asked.read();
            let answers = answers_to(&asked, &line, &accounts);
            if answers.contains(&&Answer::Running) {
                return;
            }
            pressed.set(None);
            if hits.read().is_empty() && !answers.iter().any(|answer| answer.is_refused()) {
                mail_ui_kit::motion::tell(
                    copy::status::NOTHING_MORE_ON_SERVER.to_owned(),
                    mail_ui_kit::motion::Follow::Nothing,
                );
            }
        },
    ));
    if accounts.is_empty() {
        return rsx! {};
    }
    let held = asked.read();
    let answers = answers_to(&held, &input, &accounts);
    let running = answers.contains(&&Answer::Running);
    let refused = answers.iter().any(|answer| answer.is_refused());
    let tip = outcome(&answers, hits.read().len());
    let label = match &tip {
        Some(_) => copy::aria::SEARCH_ON_SERVER_AGAIN,
        None => copy::aria::SEARCH_ON_SERVER,
    };
    rsx! {
        // The line the button searches for, which the list settles a beat after the typing: a
        // press is for this line, and its answer shows while the line is still this one.
        div {
            class: css::search_server,
            "data-line": "{input}",
            if running {
                Asking {}
            } else {
                Button {
                    bezel: Bezel::Toolbar,
                    size: ControlSize::Large,
                    image: ImagePosition::Only,
                    label,
                    icon: Some(IconSource::Glyph(if refused { Icon::TriangleAlert } else { Icon::Globe })),
                    title: Some(tip.unwrap_or_else(|| label.to_owned())),
                    common: Common {
                        aria_label: Some(label.to_owned()),
                        ..Common::default()
                    },
                    onclick: {
                        let line = input.clone();
                        let accounts = accounts.clone();
                        on_primary(move || {
                            pressed.set(Some(line.clone()));
                            for (account, _) in &accounts {
                                start(asked, line.clone(), account.clone(), How::Pressed);
                            }
                        })
                    },
                }
            }
        }
    }
}

/// What the servers of `accounts` have answered for `line`.
fn answers_to<'a>(
    asked: &'a [Asked],
    line: &str,
    accounts: &[(AccountId, String)],
) -> Vec<&'a Answer> {
    accounts
        .iter()
        .filter_map(|(account, _)| answer_for(asked, line, account.clone()))
        .collect()
}

/// A server being asked, in the globe's place and at its size.
#[component]
fn Asking() -> Element {
    let running = use_hook(|| Operation::Running(PendingToken::start()));
    rsx! {
        Tooltip { text: copy::status::SEARCHING_SERVER,
            span { class: css::search_server_asking, role: "status",
                ProgressIndicator {
                    style: ProgressStyle::Spinner,
                    progress: Progress::Unknown(running),
                    size: ControlSize::Small,
                    common: Common {
                        aria_label: Some(copy::status::SEARCHING_SERVER.to_owned()),
                        ..Common::default()
                    },
                }
            }
        }
    }
}

/// The servers a press asked for `line` that were not searched, each reason once with the
/// accounts it is about.
pub fn not_searched(
    asked: &[Asked],
    line: &str,
    accounts: &[(AccountId, String)],
) -> Vec<(Answer, Vec<String>)> {
    let mut out: Vec<(Answer, Vec<String>)> = Vec::new();
    for (account, name) in accounts {
        let refused = asked.iter().find(|a| {
            a.input == line
                && a.account == *account
                && a.how == How::Pressed
                && a.answer.is_refused()
        });
        let Some(Asked { answer, .. }) = refused else {
            continue;
        };
        match out.iter_mut().find(|(said, _)| said == answer) {
            Some((_, names)) => names.push(name.clone()),
            None => out.push((answer.clone(), vec![name.clone()])),
        }
    }
    out
}

/// Over the list: the servers a press asked that were not searched, each with why, until put away
/// or asked again.
#[component]
pub fn NotSearched(
    line: String,
    accounts: Vec<(AccountId, String)>,
    asked: Signal<Vec<Asked>>,
) -> Element {
    let several = accounts.len() > 1;
    let refused = not_searched(&asked.read(), &line, &accounts);
    rsx! {
        for (answer , names) in refused {
            InlineBanner {
                key: "{names:?}",
                severity: match answer {
                    Answer::Failed(_) => Severity::Danger,
                    Answer::Unsaid(_) | Answer::Running | Answer::Found { .. } => Severity::Warn,
                },
                text: match several {
                    true => copy::status::server_not_searched_for(&names),
                    false => copy::status::SERVER_NOT_SEARCHED.to_owned(),
                },
                detail: match &answer {
                    Answer::Failed(why) => Some(TextLine::from(why.clone())),
                    Answer::Unsaid(what) => Some(TextLine::from(copy::status::server_cannot_search(what))),
                    Answer::Running | Answer::Found { .. } => None,
                },
                common: mail_ui_kit::common::classed(css::list_said),
                onclose: {
                    let line = line.clone();
                    move |()| {
                        let mut asked = asked;
                        for one in asked.write().iter_mut() {
                            if one.input == line && one.answer == answer {
                                one.how = How::ByItself;
                            }
                        }
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::id::account_id_from_uuid;

    fn id(n: u128) -> ThreadId {
        ThreadId::from_uuid(uuid::Uuid::from_u128(n))
    }

    fn acct_account() -> AccountId {
        account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
    }

    fn found(threads: Vec<ThreadId>, more: u64) -> Answer {
        Answer::Found {
            threads,
            fetched: 0,
            more,
        }
    }

    #[test]
    fn the_globe_says_how_every_account_went_at_once() {
        let failed = || Answer::Failed("No connection.".to_owned());
        let unsaid = || Answer::Unsaid("is:pinned (kept on this computer)".to_owned());
        let cases: Vec<(Vec<Answer>, usize, Option<&str>)> = vec![
            (vec![], 0, None),
            (
                vec![found(vec![id(1)], 0), Answer::Running],
                1,
                Some("Searching the server…"),
            ),
            (
                vec![found(vec![], 0)],
                0,
                Some("Nothing more on the server"),
            ),
            // All it named is listed already.
            (
                vec![found(vec![id(1)], 0)],
                0,
                Some("Nothing more on the server"),
            ),
            (
                vec![found(vec![id(1)], 0), failed()],
                1,
                Some("1 found on the server"),
            ),
            (
                vec![found(vec![id(1)], 40), found(vec![id(2)], 8)],
                2,
                Some("2 found on the server, 48 more there"),
            ),
            (vec![failed()], 0, Some("Couldn’t search the server")),
            (
                vec![found(vec![], 0), unsaid()],
                0,
                Some("Couldn’t search the server"),
            ),
        ];
        for (answers, brought, want) in cases {
            let answers: Vec<&Answer> = answers.iter().collect();
            assert_eq!(outcome(&answers, brought).as_deref(), want, "{answers:?}");
        }
    }

    /// What a press did not get is said, one reason once; what was asked by itself is not.
    #[test]
    fn only_what_was_pressed_for_is_put_over_the_list() {
        let account =
            |n: u128| account_id_from_uuid(uuid::Uuid::from_u128(0x4000_8000_0000_0000_0000 + n));
        let accounts: Vec<(AccountId, String)> = (1..=4)
            .map(|n| (account(n), format!("Account {n}")))
            .collect();
        let asked = |n: u128, how: How, answer: Answer| Asked {
            input: "lunch".to_owned(),
            account: account(n),
            how,
            answer,
        };
        let failed = || Answer::Failed("No connection.".to_owned());
        let all = [
            asked(1, How::Pressed, failed()),
            asked(2, How::ByItself, failed()),
            asked(3, How::Pressed, found(vec![], 0)),
            asked(4, How::Pressed, failed()),
        ];
        assert_eq!(
            not_searched(&all, "lunch", &accounts),
            [(
                failed(),
                vec!["Account 1".to_owned(), "Account 4".to_owned()]
            )]
        );
        assert_eq!(not_searched(&all, "lunc", &accounts), []);
    }

    #[test]
    fn found_conversations_leave_out_what_is_listed_and_other_lines() {
        let asked = vec![
            Asked {
                input: "lunch".to_owned(),
                account: acct_account(),
                how: How::Pressed,
                answer: Answer::Found {
                    threads: vec![id(1), id(2), id(3)],
                    fetched: 2,
                    more: 0,
                },
            },
            Asked {
                input: "budget".to_owned(),
                account: acct_account(),
                how: How::Pressed,
                answer: Answer::Found {
                    threads: vec![id(9)],
                    fetched: 1,
                    more: 0,
                },
            },
        ];
        assert_eq!(
            found_threads(&asked, &Scope::All, "lunch", &[id(2)]),
            vec![id(1), id(3)]
        );
        assert_eq!(
            found_threads(&asked, &Scope::All, "lunc", &[]),
            Vec::<ThreadId>::new()
        );
        let elsewhere = Scope::Accounts(Vec::new());
        assert_eq!(
            found_threads(&asked, &elsewhere, "lunch", &[]),
            Vec::<ThreadId>::new()
        );
    }
}
