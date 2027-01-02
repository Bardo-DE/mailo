//! ⌘K's command and people rows, built from one `search::run`. The mail it finds is the list's:
//! typing in ⌘K is the list's search, so the panel draws no mail of its own.
//!
//! The ranker's sender affinity comes from the one grouped sender history the hover cards read
//! (`ui::history`): how many conversations, and whether you have written to them.
//! [`mail_core::client::search::Affinity::default`] is an empty map, and an empty map has no people, so
//! "dana" would never be a person. Who the People rows are is the contact book's answer
//! (`people.rs`), the one the composer's To field gets.

use mail_ui_kit::avatar::avatar_color;
use std::collections::HashMap;
use ui_components::prelude::*;

use super::commands::{COMMANDS, Command};
use keymap::Keymap;
use mail_core::client::Client;
use mail_core::client::search::{self, ActionHit, PersonHit, Results, Top};
use mail_domain::ThreadId;
use mail_logic::operators::{self, Tip};
use mail_ui_kit::actions;
use mail_ui_kit::menu::{MenuItem, Right, Run, Tile, Tone};
use mail_ui_model::copy::{help, menus};

/// The commands as the matcher takes them: their words, in the panel's order.
pub(in crate::ui) fn commands() -> Vec<search::Command> {
    COMMANDS
        .iter()
        .map(|command| search::Command {
            label: command.label().to_owned(),
        })
        .collect()
}

/// The command the matcher answered with: its hit carries the words it matched, which are one
/// command's (the labels are distinct, as the tests hold).
fn hit_command(hit: &ActionHit) -> Option<&'static dyn Command> {
    COMMANDS
        .iter()
        .copied()
        .find(|command| command.label() == hit.command.label)
}

/// The key a command's row carries.
pub(in crate::ui) fn action_key(command: &dyn Command) -> String {
    format!("action:{}", command.key())
}

/// What Enter does with one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui) enum Pick {
    Open(ThreadId),
    From(String),
    Action(&'static dyn Command),
}

/// The key the row was given, read back against the results that produced it.
pub(in crate::ui) fn interpret(results: &Results, key: &str) -> Option<Pick> {
    let person = |email: &str| format!("person:{}", email.to_ascii_lowercase());
    let top_person = match &results.top {
        Some(Top::Person(hit)) => Some(hit),
        _ => None,
    };
    for hit in top_person.into_iter().chain(&results.people) {
        if key == person(&hit.email) {
            return Some(Pick::From(hit.email.to_ascii_lowercase()));
        }
    }
    let top_action = match &results.top {
        Some(Top::Action(hit)) => Some(hit),
        _ => None,
    };
    top_action
        .into_iter()
        .chain(&results.actions)
        .filter_map(hit_command)
        .find(|command| key == action_key(*command))
        .map(Pick::Action)
}

/// The groups [`rows_of`] and Recent file their rows under, which
/// [`super::sections::sections`] regroups by. Not shown: the panel draws its own titles.
pub(in crate::ui) const RECENT: &str = "recent";
pub(in crate::ui) const PEOPLE: &str = "people";
pub(in crate::ui) const ACTIONS: &str = "actions";

/// The rows the panel paints for one `search::run`: its people and its commands, the one the
/// ranker put on top first among its kind. Its mail is not here: what is typed is the list's
/// search, and the list shows that mail.
pub(in crate::ui) fn rows_of(
    results: &Results,
    names: &HashMap<String, String>,
    query: &str,
    keymap: &Keymap,
) -> Vec<MenuItem> {
    let (top_person, top_action) = match &results.top {
        Some(Top::Person(hit)) => (Some(hit), None),
        Some(Top::Action(hit)) => (None, Some(hit)),
        Some(Top::Mail(_)) | None => (None, None),
    };
    let people = top_person
        .into_iter()
        .chain(&results.people)
        .map(|hit| person_item(hit, names, query, PEOPLE));
    let actions = top_action
        .into_iter()
        .chain(&results.actions)
        .map(|hit| action_item(hit, ACTIONS, keymap));
    people.chain(actions).collect()
}

fn person_item(
    hit: &PersonHit,
    names: &HashMap<String, String>,
    query: &str,
    group: &str,
) -> MenuItem {
    let email = hit.email.to_ascii_lowercase();
    let name = names
        .get(&email)
        .cloned()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| hit.email.clone());
    let threads = if hit.threads == 0 {
        "no mail from them".to_owned()
    } else if hit.threads == 1 {
        "1 thread".to_owned()
    } else {
        format!("{} threads", hit.threads)
    };
    let name_marks = query_marks(query, &name);
    let addr_marks = query_marks(query, &email);
    MenuItem {
        key: format!("person:{email}"),
        tile: Tile::Avatar {
            letter: initial(&name),
            color: avatar_color(&email),
        },
        name: name.clone(),
        help: None,
        // Tab opens them in the panel: what can be done with them, and their conversations.
        right: Right::Hint(mail_ui_model::copy::controls::OPEN_PERSON_KEY.to_owned()),
        group: Some(group.to_owned()),
        marks: name_marks.clone(),
        title: vec![
            Run {
                text: name,
                marks: name_marks,
                tone: Tone::Plain,
            },
            Run {
                text: " ".to_owned(),
                marks: Vec::new(),
                tone: Tone::Plain,
            },
            Run {
                text: email.clone(),
                marks: addr_marks,
                tone: Tone::Faint,
            },
        ],
        detail: vec![Run {
            text: format!("{email} · {threads}"),
            marks: Vec::new(),
            tone: Tone::Plain,
        }],
    }
}

/// The sidebar row, worded for the sidebar as it is: "Hide sidebar" while it is pinned, "Show
/// sidebar" while it is hidden. The key (and so what a pick does) stays the same; the marks are
/// the query's against the new wording, since the old ones indexed the old one.
pub(in crate::ui) fn restate_sidebar(mut item: MenuItem, sidebar: bool, query: &str) -> MenuItem {
    if item.key != SIDEBAR_KEY || sidebar {
        return item;
    }
    item.name = menus::SHOW_SIDEBAR.to_owned();
    item.marks = query_marks(query, &item.name);
    item
}

/// The key of the sidebar's row, which is the same whichever way it reads.
pub(in crate::ui) const SIDEBAR_KEY: &str = "action:sidebar";

fn query_marks(query: &str, text: &str) -> Vec<u32> {
    search::match_list(query, &[text])
        .into_iter()
        .next()
        .map(|hit| hit.indices)
        .unwrap_or_default()
}

/// A command row, with the chord of the standard action it is drawn from `keymap`: its first
/// chord, in the platform's own order and words (`Ctrl+N` on Windows, ⌘N on a Mac).
fn action_item(hit: &ActionHit, group: &str, keymap: &Keymap) -> MenuItem {
    let command = hit_command(hit);
    let shortcut = command
        .and_then(|command| command.standard())
        .and_then(|action| actions::hint_standard(keymap, action));
    MenuItem {
        right: shortcut.map(Right::Shortcut).unwrap_or(Right::None),
        group: Some(group.to_owned()),
        marks: hit.indices.clone(),
        ..MenuItem::icon(
            command.map_or_else(String::new, action_key),
            command.map_or(Icon::Command, |command| command.icon()),
            hit.command.label.clone(),
        )
    }
}

fn initial(name: &str) -> char {
    name.chars().next().unwrap_or('·').to_ascii_uppercase()
}

/// The chips under the field: operators offered to type, a press on one typing it, or the
/// operators the search holds, each with a remove button that takes it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui) enum Chips {
    Offered(Vec<Tip>),
    Held(Vec<String>),
}

/// The chips under the field for `query`: the usual search words while nothing is
/// typed, the operators the last word is the start of while it is one ("fr" is offered "from:",
/// "is:" all of its kinds), and otherwise the operators the search holds, so the person sees what
/// narrows it. Both come from the parser's own table ([`mail_logic::operators`]); `names` is what
/// `label:` and `account:` resolve against.
pub(in crate::ui) fn chips(query: &str, names: &dyn mail_logic::query::Names) -> Chips {
    if query.trim().is_empty() {
        return Chips::Offered(operators::usual_tips().collect());
    }
    let started = starting(query);
    if !started.is_empty() {
        return Chips::Offered(started);
    }
    Chips::Held(search::parse(query, &jiff::tz::TimeZone::UTC, names).operator_tokens)
}

/// `query` with the offered `chip` typed: in place of the word it completes, or as the whole
/// query when nothing is typed. An operator that takes no value (`is:unread`) is finished, so a
/// space follows it and the next word typed is a word of its own.
pub(in crate::ui) fn take_chip(query: &str, chip: &str) -> String {
    let kept = query.trim_end_matches(|c: char| !c.is_whitespace());
    let kept = if kept.trim().is_empty() { "" } else { kept };
    let space = if chip.ends_with([':', '-', '"', '/']) {
        ""
    } else {
        " "
    };
    format!("{kept}{chip}{space}")
}

/// `query` with `typed`, picked from the list of search words: it completes the last word when
/// that is the start of it, and otherwise follows what was typed, which stays.
pub(in crate::ui) fn add_tip(query: &str, typed: &str) -> String {
    let last = query.rsplit(char::is_whitespace).next().unwrap_or_default();
    if query.trim().is_empty() || last.is_empty() || typed.starts_with(&last.to_lowercase()) {
        take_chip(query, typed)
    } else {
        take_chip(&format!("{query} "), typed)
    }
}

/// The operators `query`'s last word is the start of, and not yet one of: none when the query
/// ends in a space, the word is whole, it starts nothing, or it is inside a quoted phrase.
fn starting(query: &str) -> Vec<Tip> {
    if query.ends_with(char::is_whitespace) || query.matches('"').count() % 2 == 1 {
        return Vec::new();
    }
    let last = query
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default()
        .to_lowercase();
    if last.is_empty() {
        return Vec::new();
    }
    // A flag's colours are offered once the field is typed, not before.
    let colours = operators::FLAG_COLOURS
        .iter()
        .filter(|_| last.starts_with("flag:"));
    operators::OPERATORS
        .iter()
        .map(|operator| &operator.tip)
        .chain(colours)
        .copied()
        .filter(|tip| tip.typed.starts_with(&last) && tip.typed != last)
        .collect()
}

/// The key of the `at`th search word's row.
fn tip_key(at: usize) -> String {
    format!("tip:{at}")
}

/// The search word the row keyed `key` is.
pub(in crate::ui) fn tip_of_key(key: &str) -> Option<Tip> {
    let at: usize = key.strip_prefix("tip:")?.parse().ok()?;
    operators::tips().nth(at)
}

/// Every search word as a row, its example and what it does, narrowed by `typed`.
pub(in crate::ui) fn tip_rows(typed: &str) -> Vec<MenuItem> {
    let typed = typed.trim().to_lowercase();
    operators::tips()
        .enumerate()
        .filter(|(_, tip)| {
            typed.is_empty()
                || tip.example.to_lowercase().contains(&typed)
                || help::search_tip(tip.about).to_lowercase().contains(&typed)
        })
        .map(|(at, tip)| MenuItem {
            help: Some(help::search_tip(tip.about).to_owned()),
            group: Some(help::SEARCH_TIPS.to_owned()),
            ..MenuItem::icon(tip_key(at), Icon::Search, tip.example)
        })
        .collect()
}

/// `query` with its last word completed to the first operator it starts, for Tab; `None` when
/// it starts none.
pub(in crate::ui) fn complete_syntax(query: &str) -> Option<String> {
    let tip = starting(query).into_iter().next()?;
    Some(take_chip(query, tip.typed))
}

/// Run the menu's search. Its People are the contact book's, as [`super::people::from_book`]
/// puts them.
pub(in crate::ui) async fn search_now(
    client: &Client,
    query: &str,
    now: jiff::Timestamp,
) -> (Results, HashMap<String, String>) {
    let history = mail_ui_kit::history::history(client).await;
    let (affinity, mut names) = (history.affinity(), history.names());
    let typed = query.to_owned();
    let mut results = client
        .on_runtime(async move |client| match client.source().read().await {
            Ok(mut read) => {
                search::run(
                    &typed,
                    &mut mail_core::client::search::StoreSource(&mut read),
                    &affinity,
                    &commands(),
                    now,
                )
                .await
            }
            Err(why) => {
                log::warn!("search: the store could not be read: {why}");
                Results::default()
            }
        })
        .await;
    super::people::from_book(&mut results, &mut names, client, query, &history).await;
    (results, names)
}
