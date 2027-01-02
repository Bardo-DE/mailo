//! The search bar's rows over the reference fixture, what its commands do, and the pages its
//! screenshots are taken from. How the bar itself behaves is `bar_tests.rs`.

use super::items::{
    Chips, Pick, chips, complete_syntax, interpret, rows_of, search_now, take_chip,
};
use super::*;
use crate::ui::fixtures::work;
use dioxus::core::VirtualDom;
use keymap::Platform;
use mail_core::client::search::{Results, Top};
use mail_core::client::testing::Store;
use mail_ui_kit::menu::Right;
use mail_ui_kit::view::Shell;
use std::collections::HashMap;
use std::sync::Arc;

/// `platform`'s conventions as a window's keymap, for the hints beside the commands.
fn conventional(platform: Platform) -> keymap::Keymap {
    keymap::Keymap::conventional(platform)
}

async fn at_dana(store: &Arc<Store>) -> (Results, HashMap<String, String>) {
    search_now(
        &crate::ui::fixtures::client(store),
        "dana",
        jiff::Timestamp::now(),
    )
    .await
}

/// The addresses the ⌘K menu's person rows name for `query`, top hit first, as drawn.
pub(in crate::ui) async fn people_for(store: &Arc<Store>, query: &str) -> Vec<String> {
    let (results, names) = search_now(
        &crate::ui::fixtures::client(store),
        query,
        jiff::Timestamp::now(),
    )
    .await;
    rows_of(&results, &names, query, &conventional(Platform::MacOs))
        .into_iter()
        .filter_map(|item| item.key.strip_prefix("person:").map(str::to_owned))
        .collect()
}

/// The sidebar's row reads as what picking it does: "Hide sidebar" while it is pinned, "Show
/// sidebar" while it is hidden, under one key either way, and no other row is touched.
#[tokio::test]
async fn the_sidebar_row_names_what_a_pick_does() {
    use super::items::{SIDEBAR_KEY, restate_sidebar};
    let built = work().await;
    let (results, names) = search_now(
        &crate::ui::fixtures::client(&built.store),
        "",
        jiff::Timestamp::now(),
    )
    .await;
    let items = rows_of(&results, &names, "", &conventional(Platform::MacOs));
    let wording = |sidebar: bool, query: &str| -> Vec<(String, String)> {
        items
            .iter()
            .cloned()
            .map(|item| restate_sidebar(item, sidebar, query))
            .map(|item| (item.key, item.name))
            .collect()
    };
    let at = |rows: &[(String, String)], key: &str| {
        rows.iter()
            .find(|(k, _)| k == key)
            .map(|(_, name)| name.clone())
    };
    const CASES: &[(&str, bool, &str)] = &[
        ("pinned", true, mail_ui_model::copy::menus::HIDE_SIDEBAR),
        ("hidden", false, mail_ui_model::copy::menus::SHOW_SIDEBAR),
    ];
    for (name, sidebar, want) in CASES {
        let rows = wording(*sidebar, "");
        assert_eq!(at(&rows, SIDEBAR_KEY).as_deref(), Some(*want), "{name}");
    }
    // Every other row keeps its name.
    let (pinned, hidden) = (wording(true, ""), wording(false, ""));
    let others = |rows: &[(String, String)]| -> Vec<(String, String)> {
        rows.iter()
            .filter(|(k, _)| k != SIDEBAR_KEY)
            .cloned()
            .collect()
    };
    assert_eq!(others(&pinned), others(&hidden));
}

#[tokio::test]
async fn the_renamed_sidebar_row_is_marked_for_its_own_wording() {
    use super::items::{SIDEBAR_KEY, restate_sidebar};
    let built = work().await;
    let (results, names) = search_now(
        &crate::ui::fixtures::client(&built.store),
        "sidebar",
        jiff::Timestamp::now(),
    )
    .await;
    let items = rows_of(&results, &names, "sidebar", &conventional(Platform::MacOs));
    let row = items
        .into_iter()
        .find(|item| item.key == SIDEBAR_KEY)
        .expect("the sidebar row matches");
    let renamed = restate_sidebar(row, false, "sidebar");
    assert_eq!(renamed.name, mail_ui_model::copy::menus::SHOW_SIDEBAR);
    let marked: String = renamed
        .name
        .chars()
        .enumerate()
        .filter(|(index, _)| renamed.marks.contains(&(*index as u32)))
        .map(|(_, c)| c)
        .collect();
    assert_eq!(marked, mail_ui_model::copy::aria::SIDEBAR);
}

/// The chips under the field: the syntax while nothing is typed or while the last word starts an
/// operator, which Tab completes; otherwise the operators the search holds.
#[test]
fn the_chips_offer_the_syntax_until_a_search_holds_operators() {
    let usual = Chips::Offered(mail_logic::operators::usual_tips().collect());
    let Chips::Offered(offered_first) = &usual else {
        panic!("the usual words are offered");
    };
    assert_eq!(offered_first.len(), 6, "each usual word is in the table");
    // What Tab or a press would type, for the chips offered.
    let typed = |query: &str| match chips(query, &mail_logic::query::unnamed) {
        Chips::Offered(tips) => tips.iter().map(|tip| tip.typed).collect::<Vec<_>>(),
        Chips::Held(_) => Vec::new(),
    };
    let offered: &[(&str, &[&str])] = &[
        ("lunch fr", &["from:"]),
        (
            "is:",
            &[
                "is:unread",
                "is:read",
                "is:starred",
                "is:unstarred",
                "is:pinned",
                "is:snoozed",
                "is:muted",
                "is:kept",
                "is:vip",
                "is:list",
            ],
        ),
        ("lunch is:unr", &["is:unread"]),
    ];
    let held: &[(&str, &[&str])] = &[
        ("from:dana spec", &["from:dana"]),
        ("lunch ", &[]),
        ("from:", &[]),
    ];
    assert_eq!(chips("", &mail_logic::query::unnamed), usual);
    assert_eq!(chips("   ", &mail_logic::query::unnamed), usual);
    for (query, want) in offered {
        assert_eq!(typed(query), *want, "{query:?}");
    }
    for (query, want) in held {
        let want = want.iter().map(|chip| (*chip).to_owned()).collect();
        assert_eq!(
            chips(query, &mail_logic::query::unnamed),
            Chips::Held(want),
            "{query:?}"
        );
    }
    assert_eq!(complete_syntax("lunch fr").as_deref(), Some("lunch from:"));
    assert_eq!(complete_syntax("is:unr").as_deref(), Some("is:unread "));
    assert!(
        !matches!(
            chips("subject:\"lunch fr", &mail_logic::query::unnamed),
            Chips::Offered(_)
        ),
        "nothing is offered inside a phrase"
    );
    assert_eq!(complete_syntax("lunch"), None);
}

/// The list of search words holds every one of the parser's, and a pick keeps what was typed.
#[test]
fn every_search_word_is_listed_and_picking_one_keeps_what_was_typed() {
    let rows = super::items::tip_rows("");
    for tip in mail_logic::operators::tips() {
        assert!(
            rows.iter()
                .any(|row| super::items::tip_of_key(&row.key) == Some(tip)),
            "{}",
            tip.example
        );
    }
    const CASES: &[(&str, &str, &str)] = &[
        ("", "from:", "from:"),
        ("lunch", "from:", "lunch from:"),
        ("lunch fr", "from:", "lunch from:"),
        ("lunch ", "is:unread", "lunch is:unread "),
        ("lunch", "-", "lunch -"),
    ];
    for (query, typed, want) in CASES {
        assert_eq!(super::items::add_tip(query, typed), *want, "{query:?}");
    }
}

/// A press on an offered chip types it, in place of the word it completes; a held operator's
/// remove button takes it and its value out, and the words around it close up.
#[test]
fn an_offered_chip_is_typed_and_a_held_one_removed() {
    assert_eq!(take_chip("", "from:"), "from:");
    assert_eq!(take_chip("  ", "to:"), "to:");
    assert_eq!(take_chip("lunch fr", "from:"), "lunch from:");
    assert_eq!(take_chip("is:u", "is:unread"), "is:unread ");
    assert_eq!(take_chip("", "has:attachment"), "has:attachment ");
    const CASES: &[(&str, usize, Option<&str>)] = &[
        ("from:dana", 0, Some("")),
        ("from:dana lunch", 0, Some("lunch")),
        ("lunch from:dana", 0, Some("lunch")),
        ("spec from:dana  lunch", 0, Some("spec lunch")),
        ("from:dana is:unread spec", 1, Some("from:dana spec")),
        ("from:ada OR from:bob spec", 0, Some("spec")),
        ("from:dana", 1, None),
        ("lunch", 0, None),
    ];
    for (query, at, want) in CASES {
        assert_eq!(
            mail_core::client::search::without_operator(query, *at, &mail_logic::query::unnamed)
                .as_deref(),
            *want,
            "{query:?} {at}"
        );
    }
}

/// The People row's name keeps the typed characters marked, as the ⌘K menu drew them. the UI kit's
/// `Menu` draws no marks in a title yet, so they are data the panel holds, not markup.
#[tokio::test]
async fn dana_is_marked_in_the_persons_name() {
    let built = work().await;
    let (results, names) = at_dana(&built.store).await;
    let person = rows_of(&results, &names, "dana", &conventional(Platform::MacOs))
        .into_iter()
        .find(|item| item.key.starts_with("person:"))
        .expect("a person for dana");
    let name = &person.title[0];
    let marked: String = name
        .text
        .chars()
        .enumerate()
        .filter(|(index, _)| name.marks.contains(&(*index as u32)))
        .map(|(_, c)| c)
        .collect();
    assert_eq!(marked, "Dana", "the person's name marks {marked:?}");
}

/// Every command the panel offers, by the key its row carries. A command added to the panel is
/// added here, and a label renamed changes nothing in this table.
const EVERY_COMMAND: &[&str] = &[
    "action:compose",
    "action:write-to",
    "action:from-template",
    "action:edit-template",
    "action:forward-attached",
    "action:reply-list",
    "action:redirect",
    "action:edit-as-new",
    "action:report-phishing",
    "action:not-phishing",
    "action:remind",
    "action:stop-reminding",
    "action:apply-rules",
    "action:print",
    "action:sync",
    "action:empty-trash",
    "action:empty-spam",
    "action:clear-history",
    "action:tidy-up",
    "action:sidebar",
    "action:conversations",
    "action:add-account",
    "action:import",
    "action:export",
    "action:contacts",
    "action:import-contacts",
    "action:export-contacts",
    "action:new-view",
    "action:settings",
    "action:keyboard-shortcuts",
    "action:report-problem",
];

/// Each row the panel draws for a command carries its key, and that key reads back as that
/// command, whichever way the row is worded: as one of the Actions and as the top hit.
#[test]
fn every_palette_row_is_run_by_its_command() {
    use super::commands::COMMANDS;
    use super::items::action_key;
    use mail_core::client::search::{ActionHit, Command as Words};
    let listed: Vec<String> = COMMANDS
        .iter()
        .map(|command| action_key(*command))
        .collect();
    assert_eq!(
        listed, EVERY_COMMAND,
        "the panel's commands and this table differ"
    );
    let keymap = conventional(Platform::MacOs);
    for command in COMMANDS {
        let key = action_key(*command);
        let hit = ActionHit {
            command: Words {
                label: command.label().to_owned(),
            },
            score: 0,
            indices: Vec::new(),
        };
        let cases = [
            (
                "an action",
                Results {
                    actions: vec![hit.clone()],
                    ..Results::default()
                },
            ),
            (
                "the top hit",
                Results {
                    top: Some(Top::Action(hit.clone())),
                    ..Results::default()
                },
            ),
        ];
        for (name, results) in cases {
            let rows = rows_of(&results, &HashMap::new(), "", &keymap);
            assert_eq!(
                rows.iter().map(|row| row.key.as_str()).collect::<Vec<_>>(),
                [key.as_str()],
                "{key} as {name}"
            );
            assert_eq!(
                interpret(&results, &key),
                Some(Pick::Action(*command)),
                "{key} as {name}"
            );
        }
    }
}

/// Two commands with one label would be one row the matcher cannot tell apart.
#[test]
fn no_two_commands_share_a_label() {
    let labels: Vec<&str> = super::commands::COMMANDS
        .iter()
        .map(|command| command.label())
        .collect();
    let mut sorted = labels.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), labels.len(), "{labels:?}");
}

/// A button that runs `command`, as Enter on its row in the menu does.
#[component]
fn Runs(command: &'static dyn Command) -> Element {
    let shell = use_signal(|| Shell {
        bar: Bar::Open(mail_ui_kit::view::BarOpen::over(String::new())),
        ..Shell::default()
    });
    let pages = use_signal(|| 1u32);
    let side = mail_ui_kit::side::use_side(false);
    // Named by its command, not a fixed word: the fixture sees only attributes the template fills
    // in.
    let name = format!("run {command:?}");
    rsx! {
        button {
            "aria-label": name,
            onclick: move |_| {
                perform(
                    command,
                    Acts {
                        shell,
                        pages,
                        side,
                    },
                );
            },
        }
    }
}

/// Settings… is the one row for Settings: it opens the window, which keeps its own pages.
#[tokio::test]
async fn settings_opens_the_settings_window() {
    use crate::ui::settings_tests::window::Asked;
    use mail_ui_kit::settings_at::SettingsWindows;
    let command: &'static dyn Command = &Settings;
    crate::ui::fixtures::dispatching();
    let asked = Arc::new(Asked::default());
    let mut dom = VirtualDom::new_with_props(Runs, RunsProps { command })
        .with_root_context(SettingsWindows(asked.clone()));
    let seen = crate::ui::fixtures::rebuild_into(&mut dom);
    crate::ui::fixtures::click(
        &mut dom,
        seen.one("aria-label", &format!("run {command:?}")),
    );
    assert_eq!(asked.asks().len(), 1, "{:?}", asked.asks());
}

/// The chord beside a command is the one the keymap binds, in the platform's own words: a Mac
/// draws glyphs, Windows draws Ctrl and its own key for the sidebar.
#[tokio::test]
async fn a_command_s_hint_is_drawn_for_the_platform() {
    let built = work().await;
    let (results, names) = search_now(
        &crate::ui::fixtures::client(&built.store),
        "",
        jiff::Timestamp::now(),
    )
    .await;
    let hint = |platform: Platform, key: &str| -> Option<String> {
        rows_of(&results, &names, "", &conventional(platform))
            .into_iter()
            .find(|item| item.key == key)
            .and_then(|item| match item.right {
                Right::Shortcut(text) => Some(text),
                _ => None,
            })
    };
    const CASES: &[(&str, &str, &str)] = &[
        ("action:compose", "\u{2318}N", "Ctrl+N"),
        ("action:print", "\u{2318}P", "Ctrl+P"),
        ("action:sidebar", "\u{2303}\u{2318}S", "F9"),
    ];
    for (key, mac, windows) in CASES {
        assert_eq!(
            hint(Platform::MacOs, key).as_deref(),
            Some(*mac),
            "{key} on a Mac"
        );
        assert_eq!(
            hint(Platform::Windows, key).as_deref(),
            Some(*windows),
            "{key} on Windows"
        );
    }
}
