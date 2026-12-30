//! The root of an account's rules: its rules in the order
//! they run, a row each with its switch, its name and what it does, then New Rule…, and while there
//! are none a few suggestions ([`suggest`]); and how a rule being applied
//! to the mail already here goes. On an account whose server cannot run rules, one line says they
//! run only while mailo is open.
//!
//! A rule's row opens its page. Its right-click menu moves it up or down the order (the UI kit's lists
//! have no drag to reorder), or deletes it.

use dioxus::prelude::*;
use mail_domain::{Rule, RuleState};
use mail_logic::rules::server::ServerCopy;
use ui_components::base::press::{PointerButton, Press};
use ui_components::components::lists::row::size::RowSize;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use super::server::reach;
use super::work::{self, Listed, Step};
use super::{Said, open, row_id, suggest, when};
use mail_ui_kit::common::Problem;
use mail_ui_kit::common::add_mark;
use mail_ui_kit::data::AccountRow;
use mail_ui_kit::files::Phase;
use mail_ui_kit::key_list::KeyList;
use mail_ui_kit::menu::{Floating, MenuItem};
use mail_ui_kit::motion::{Follow, Restore, tell};
use mail_ui_kit::view::{RuleStart, RulesAt, Shell, Suggestion};
use mail_ui_model::copy;

/// The keys of the list's rows that are not a rule's.
const NEW: &str = " new";
const NONE: &str = " none";

/// The list, for `row`.
#[component]
pub fn RulesList(
    shell: Signal<Shell>,
    row: AccountRow,
    said: Said,
    pushed: Callback<AccountRow>,
    phase: Signal<Phase>,
    running: Signal<String>,
) -> Element {
    // A write of ours, or the toast's Undo putting a deleted rule back, moves the store.
    let listing = use_resource({
        let account = row.id.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(
                mail_core::client::Watch::RULES | mail_core::client::Watch::ACCOUNTS,
            );
            let account = account.clone();
            let client = mail_ui_kit::live::client();
            async move { work::listed(&client, account).await }
        }
    });
    // What the server is owed of these rules, while it has refused them.
    let owed = use_resource({
        let account = row.id.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::RULES);
            let account = account.clone();
            let client = mail_ui_kit::live::client();
            async move {
                client
                    .stored()
                    .server_owed(account, ServerCopy::Rules)
                    .await
                    // One that cannot be read is not known to be owed to the server.
                    .unwrap_or_default()
            }
        }
    });
    // The rule whose menu is open, and where the right click was.
    let menu = use_signal(|| None::<(Listed, Rect)>);
    // What a rule's menu asks, done here, as the menu closes on the pick.
    let acted = use_callback({
        let row = row.clone();
        move |(key, rule): (String, Rule)| {
            let row = row.clone();
            spawn(async move { act(&key, &rule, &row, said, pushed).await });
        }
    });
    // Nothing is listed until the first read is in.
    let (rules, failed) = match listing.read().clone() {
        Some(Ok(rules)) => (rules, None),
        Some(Err(why)) => (Vec::new(), Some(why)),
        None => (Vec::new(), None),
    };
    let ordered = rules.clone();
    let listed_ids: Vec<_> = rules.iter().map(|listed| listed.rule.id).collect();
    let open_keyed = move |key: String| {
        if let Some(id) = listed_ids.iter().find(|id| id.to_string() == key) {
            open(shell, RulesAt::Rule(*id));
        }
    };
    let mut items: Vec<ListItem<String>> = Vec::new();
    if let Some(failed) = failed {
        items.push(ListItem::row(
            NONE.to_owned(),
            failed.clone(),
            rsx! { Row { title: failed, size: RowSize::Settings } },
        ));
    }
    for listed in rules {
        let key = listed.rule.id.to_string();
        let name = listed.rule.name.clone();
        items.push(ListItem::row(
            key.clone(),
            name,
            rsx! {
                RuleRow {
                    key: "{key}",
                    listed,
                    shell,
                    row: row.clone(),
                    said,
                    pushed,
                    menu,
                }
            },
        ));
    }
    let new_id = row_id(RulesAt::New(RuleStart::Blank));
    // New Rule is a list of its own under the rules, as New Space is under the Spaces.
    let add = vec![ListItem::row(
        NEW.to_owned(),
        copy::controls::NEW_RULE.to_owned(),
        rsx! {
            Row {
                leading: add_mark(),
                title: copy::controls::NEW_RULE,
                size: RowSize::Settings,
                onclick: move |_| open(shell, RulesAt::New(RuleStart::Blank)),
                common: Common { id: new_id, aria_label: Some(copy::controls::NEW_RULE.to_owned()), ..Common::default() },
            }
        },
    )];
    let empty = items.is_empty();
    // Said only where the server will not run them: elsewhere they run there too, unremarked.
    // Said too where the server has refused them, and so runs what it had before.
    let note = reach(&row.plan)
        .is_err()
        .then(|| copy::status::RULES_RUN_HERE.to_owned())
        .or_else(|| {
            let why = owed().flatten()?.refused?;
            Some(if why.is_fault(ServerCopy::Rules) {
                copy::status::rules_not_on_server(&copy::status::server_refused(&why))
            } else {
                copy::status::RULES_RUN_HERE.to_owned()
            })
        });
    rsx! {
        Form {
            // With no rules yet, New Rule stands alone and says where they would run.
            if !empty {
                FormSection { footer: note.clone(),
                    KeyList { label: copy::titles::RULES, items, onpick: open_keyed }
                }
            }
            FormSection { footer: if empty { note } else { None },
                KeyList {
                    label: copy::aria::ADD_A_RULE,
                    items: add,
                    onpick: move |_| open(shell, RulesAt::New(RuleStart::Blank)),
                }
            }
            if empty {
                FormSection { title: Some(copy::suggest::TITLE.to_owned()),
                    KeyList {
                        label: copy::suggest::TITLE,
                        items: suggest::ALL.into_iter().map(|rule| suggested(shell, rule)).collect::<Vec<_>>(),
                        onpick: move |key: String| {
                            if let Some(rule) = suggest::ALL.into_iter().find(|rule| suggest::row_id(*rule) == key) {
                                open(shell, RulesAt::New(RuleStart::Suggested(rule)));
                            }
                        },
                    }
                }
            }
            RunProgress { phase, name: running() }
        }
        if let Some((listed, at)) = menu() {
            RuleMenu { listed, at, row, rules: ordered, menu, acted }
        }
    }
}

/// A suggested rule's row, which opens a new rule's page filled in with it.
fn suggested(shell: Signal<Shell>, rule: Suggestion) -> ListItem<String> {
    let (title, icon) = suggest::face(rule);
    let id = suggest::row_id(rule);
    ListItem::row(
        id.clone(),
        title.to_owned(),
        rsx! {
            Row {
                leading: RowLeading::Icon(icon),
                title,
                size: RowSize::Settings,
                accessory: Accessory::Chevron,
                onclick: move |_| open(shell, RulesAt::New(RuleStart::Suggested(rule))),
                common: Common { id: Some(id), aria_label: Some(title.to_owned()), ..Common::default() },
            }
        },
    )
}

/// One rule: its name over when it acts and what it does, and its switch. A press opens its page; a right click, its menu.
#[component]
fn RuleRow(
    listed: Listed,
    shell: Signal<Shell>,
    row: AccountRow,
    said: Said,
    pushed: Callback<AccountRow>,
    menu: Signal<Option<(Listed, Rect)>>,
) -> Element {
    let rule = listed.rule.clone();
    let on = rule.state == RuleState::Enabled;
    let id = rule.id;
    let element = row_id(RulesAt::Rule(id));
    let toggled = rule.clone();
    let opened = listed.clone();
    rsx! {
        Row {
            title: rule.name.clone(),
            detail: TextLine::from(copy::status::rule_line(&when::said(&listed.when), &listed.does)),
            size: RowSize::Settings,
            accessory: Accessory::Toggle {
                value: if on { Check::On } else { Check::Off },
                on_toggle: EventHandler::new(move |_| {
                    let state = if on { RuleState::Disabled } else { RuleState::Enabled };
                    let (toggled, row) = (toggled.clone(), row.clone());
                    spawn(async move {
                        let client = mail_ui_kit::live::client();
                        wrote(work::switch(&client, &toggled, state).await, &row, said, pushed);
                    });
                }),
            },
            onclick: move |press: Press| {
                if press.button == PointerButton::Secondary {
                    let mut menu = menu;
                    menu.set(Some((opened.clone(), Rect { origin: press.at, size: Size::default() })));
                } else {
                    open(shell, RulesAt::Rule(id));
                }
            },
            common: Common { id: element, ..Common::default() },
        }
    }
}

/// A write's end: a failure said, or the script put on the server. The list reads the store
/// again as it moves.
pub fn wrote(
    done: Result<(), String>,
    row: &AccountRow,
    mut said: Said,
    pushed: Callback<AccountRow>,
) {
    match done {
        Ok(()) => pushed.call(row.clone()),
        Err(why) => said.set(Some(Err(why))),
    }
}

/// The keys of a rule's menu.
const UP: &str = "up";
const DOWN: &str = "down";
const DELETE: &str = "delete";

fn item(key: &str, icon: Icon, name: &str) -> MenuItem {
    MenuItem::icon(key, icon, name)
}

/// A rule's menu's rows: Move Up and Move Down only where it can move.
pub fn rule_items(first: bool, last: bool) -> Vec<MenuItem> {
    let mut items = Vec::new();
    if !first {
        items.push(item(UP, Icon::ChevronUp, copy::menus::MOVE_UP));
    }
    if !last {
        items.push(item(DOWN, Icon::ChevronDown, copy::menus::MOVE_DOWN));
    }
    items.push(item(DELETE, Icon::Trash, copy::menus::DELETE_RULE));
    items
}

/// The menu a right click on a rule opens, at the pointer; `acted` does what is picked.
#[component]
fn RuleMenu(
    listed: Listed,
    at: Rect,
    row: AccountRow,
    rules: Vec<Listed>,
    menu: Signal<Option<(Listed, Rect)>>,
    acted: Callback<(String, Rule)>,
) -> Element {
    let place = rules.iter().position(|one| one.rule.id == listed.rule.id);
    let first = place == Some(0);
    let last = place.is_some_and(|at| at + 1 == rules.len());
    let items = rule_items(first, last);
    let rule = listed.rule.clone();
    rsx! {
        Floating {
            anchor: None,
            placed: Some(at),
            title: rule.name.clone(),
            items,
            on_pick: move |key: String| {
                let mut menu = menu;
                menu.set(None);
                acted.call((key, rule.clone()));
            },
            on_close: move |()| {
                let mut menu = menu;
                menu.set(None);
            },
        }
    }
}

/// Do what `key` in a rule's menu asks.
async fn act(key: &str, rule: &Rule, row: &AccountRow, said: Said, pushed: Callback<AccountRow>) {
    let client = mail_ui_kit::live::client();
    match key {
        UP | DOWN => {
            let step = if key == UP { Step::Up } else { Step::Down };
            let moved = work::reorder(&client, rule.account.clone(), rule.id, step).await;
            wrote(moved, row, said, pushed);
        }
        DELETE => {
            let deleted = work::delete(&client, rule)
                .await
                .map(|text| tell(text, Follow::Restore(Restore::Rule(rule.clone()))));
            wrote(deleted, row, said, pushed);
        }
        _ => {}
    }
}

/// A rule applied to the mail already here, while it runs, as a bar; a run that stopped is said in a dialog, which
/// closing puts back to nothing. A run that finished says nothing: what it did is in the mail.
#[component]
pub fn RunProgress(phase: Signal<Phase>, name: String) -> Element {
    match phase() {
        Phase::Ready | Phase::Finished(_) => rsx! {},
        Phase::Running { done, of } => {
            let share = (done.min(of) * 1000).checked_div(of).unwrap_or(0);
            rsx! {
                FormSection {
                    mail_ui_kit::pending::Meter {
                        label: format!("Running “{name}”…"),
                        thousandths: u16::try_from(share).unwrap_or(1000),
                    }
                }
            }
        }
        Phase::Failed(why) => {
            let mut phase = phase;
            rsx! {
                Problem {
                    title: copy::titles::did_not_run(&name),
                    why,
                    onclose: move |()| phase.set(Phase::Ready),
                }
            }
        }
    }
}
