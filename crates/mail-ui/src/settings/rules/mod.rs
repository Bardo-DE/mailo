//! The Rules page of Settings: a pane of two levels, of the account Settings is on
//! ([`crate::settings::window::tiles`]). Its root is that account's rules, in the order they run; a
//! rule, or a new one, pushes its page over them. And the Vacation Reply page, Settings' next
//! ([`vacation`]).
//!
//! The search bar's "Rules Settings" opens Settings on it. Everything it writes goes through the
//! same rows `mailo rules` and `mailo vacation` use — [`work`] and [`away`] are those questions
//! and writes as functions; the parts only draw them. One account at a time, because a rule acts
//! on one account's labels and folders, and a server runs one account's script.
//!
//! Server work is never a step the person takes: every save (a rule kept, switched, moved or
//! deleted, the vacation reply kept) puts the account's script on its server as `mailo sieve
//! push` does ([`server`]), and only what the server did not take or will not run is said, at
//! the head of the page. An account whose server runs no rules keeps them here, and nothing is
//! said.
//!
//! The pages are the UI kit's `PaneStack`; which are shown is the window's `Shell` (`rules_pane`).

pub mod apply;
pub mod away;
pub mod conditions;
pub mod editor;
pub mod list;
pub mod server;
pub mod suggest;
pub mod vacation;
pub mod when;
pub mod work;

use dioxus::prelude::*;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use crate::settings::unsaved::leave;
use crate::settings::window::tiles::OfAccount;
use editor::RulePage;
use list::RulesList;
use mail_core::client::Client;
use mail_core::client::rules::server::AwayServer;
use mail_domain::AccountId;
use mail_domain::Rule;
use mail_logic::rules::server::{Refusal, ServerCopy};
use mail_proto::sieve::NotRunning;
use mail_ui_kit::common::Told;
use mail_ui_kit::data::AccountRow;
use mail_ui_kit::files::{Phase, run};
use mail_ui_kit::view::{RuleStart, RulesAt, Shell};
use mail_ui_model::copy;
use server::{AwaySetter, Pusher, put, reach, reach_away, set_away};
pub use vacation::VacationPage;

/// What the last act on the page came to, when it failed: said in a dialog until it is closed.
pub type Said = Signal<Option<Result<String, String>>>;

/// The stack's element id: its back button is `rules-pane-back-detail`.
const STACK: &str = "rules-pane";

/// The element id of the row that opens `at`, where the keyboard goes back to.
pub fn row_id(at: RulesAt) -> Option<String> {
    match at {
        RulesAt::List => None,
        RulesAt::Rule(id) => Some(format!("rules-pane-open-{id}")),
        RulesAt::New(RuleStart::Suggested(rule)) => Some(suggest::row_id(rule)),
        RulesAt::New(_) => Some("rules-pane-new".to_owned()),
    }
}

/// Push `at` over the page shown.
pub fn open(mut shell: Signal<Shell>, at: RulesAt) {
    let pushed = shell.peek().rules_pane.pushed(at);
    shell.write().rules_pane = pushed;
}

/// Back one page, as the back button, Escape and ⌘[ ask: a rule with unsaved changes asks first.
pub fn back(shell: Signal<Shell>) {
    leave(move || popped(shell));
}

/// Back one page from one that has nothing left to lose: it was saved or deleted.
fn popped(mut shell: Signal<Shell>) {
    let back = shell.peek().rules_pane.popped();
    shell.write().rules_pane = back;
}

/// The page: the account's rules at its root, a rule's page over them.
#[component]
pub fn RulesPage(shell: Signal<Shell>) -> Element {
    let rows = mail_ui_kit::data::use_account_rows();
    let path = shell.read().rules_pane.clone();
    let said: Said = use_signal(|| None);
    // A rule or vacation reply kept here that its server did not take, said apart from a write
    // that did not happen at all.
    let unpushed: Said = use_signal(|| None);
    // A rule applied to the mail already here, as it runs: started as its page saves it and goes
    // back, so it is held here, and the list draws its bar.
    let phase = use_signal(|| Phase::Ready);
    let running = use_signal(String::new);
    let applied = use_callback(move |rule: Rule| apply(rule, phase, running));
    // Every save ends here: the account's script goes to its server, off the thread that draws,
    // and only a failure is said. Made here, so a push outlives the rule's page it was saved on.
    let pushed = use_callback(move |row: AccountRow| push(row, unpushed));
    // The names of the rules, read again with each change, for the titles of their pages.
    let names = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(
            mail_core::client::Watch::RULES | mail_core::client::Watch::ACCOUNTS,
        );
        let accounts: Vec<AccountId> = rows.read().iter().map(|row| row.id.clone()).collect();
        let client = mail_ui_kit::live::client();
        async move {
            let mut names = std::collections::HashMap::new();
            for account in accounts {
                // An account whose rules cannot be read names none: its pages are titled by it.
                if let Ok(rules) = client.stored().rules(account).await {
                    names.extend(rules.into_iter().map(|rule| (rule.id, rule.name)));
                }
            }
            names
        }
    });
    let title = use_callback(move |at: RulesAt| match at {
        RulesAt::List => copy::titles::RULES.to_owned(),
        RulesAt::New(_) => copy::titles::NEW_RULE.to_owned(),
        RulesAt::Rule(id) => names
            .read()
            .as_ref()
            .and_then(|names| names.get(&id).cloned())
            .unwrap_or_else(|| copy::titles::RULES.to_owned()),
    });
    let list = use_callback(move |row: AccountRow| {
        rsx! { RulesList { shell, row, said, pushed, phase, running } }
    });
    let page = use_callback(move |at: RulesAt| match at {
        RulesAt::List => rsx! { OfAccount { shell, draw: list } },
        at => rsx! { OneRule { key: "{at:?}", shell, at, said, pushed, applied } },
    });
    let opener = use_callback(row_id);
    rsx! {
        PaneStack::<RulesAt> {
            path,
            title,
            page,
            opener: Some(opener),
            on_back: move |()| back(shell),
            common: Common { id: Some(STACK.to_owned()), ..Common::default() },
        }
        Told { title: copy::titles::NOT_SAVED, said }
        Told { title: copy::titles::NOT_ON_SERVER, said: unpushed }
    }
}

/// A rule's page, of the account Settings is on.
#[component]
fn OneRule(
    shell: Signal<Shell>,
    at: RulesAt,
    said: Said,
    pushed: Callback<AccountRow>,
    applied: Callback<Rule>,
) -> Element {
    let draw = use_callback(move |row: AccountRow| {
        rsx! { RulePage { shell, row, at: at.clone(), said, pushed, applied } }
    });
    rsx! { OfAccount { shell, draw } }
}

/// Apply `rule` to the mail already here, as `mailo rules run` does, its bar in `phase`; the
/// window's lists follow once it ends.
fn apply(rule: Rule, phase: Signal<Phase>, mut running: Signal<String>) {
    let client = mail_ui_kit::live::client();
    running.set(rule.name.clone());
    spawn(async move {
        let of = client
            .rules_manage()
            .conversations(rule.account.clone(), jiff::Timestamp::now())
            .await;
        run(
            phase,
            of,
            move |report| async move {
                work::run(&client, &rule, jiff::Timestamp::now(), move |done| {
                    report(done)
                })
                .await
            },
            // What it wrote draws the window again: nothing more to do after.
            || {},
        );
    });
}

/// Put `row`'s rules and vacation reply on its server, when it has one that runs them, in a task of
/// the window's, saying only what did not get there to run, in `said`.
fn push(row: AccountRow, mut said: Said) {
    if let Err(why) = reach(&row.plan) {
        log::debug!("{}: no server to put the rules on: {why}", row.address);
        return;
    }
    let client = mail_ui_kit::live::client();
    let push = try_consume_context::<Pusher>()
        .unwrap_or_else(Pusher::server)
        .0;
    spawn(async move {
        let why = match put(&client, &row, &push, jiff::Timestamp::now()).await {
            Ok(None) => return,
            Ok(Some(NotRunning::OtherScript { active })) => {
                copy::errors::other_script_runs(&active)
            }
            Ok(Some(NotRunning::NoVacation)) => copy::errors::NO_SERVER_REPLY.to_owned(),
            Ok(Some(NotRunning::ReplyNotBegun)) => copy::errors::REPLY_NOT_STARTED.to_owned(),
            // Where there is no service, the rules run here and the reply's page says so.
            Err(_) if no_service(&client, &row).await => return,
            Err(failed) => copy::errors::not_on_server(&failed),
        };
        said.set(Some(Err(why)));
    });
}

/// Whether the last send found no service on `row`'s server to take anything.
async fn no_service(client: &Client, row: &AccountRow) -> bool {
    for copy in [ServerCopy::Rules, ServerCopy::Reply] {
        let owed = client.stored().server_owed(row.id.clone(), copy).await;
        // one that cannot be read leaves the failure to be said
        let why = owed.ok().flatten().and_then(|owed| owed.refused);
        if why == Some(Refusal::NoService) {
            return true;
        }
    }
    false
}

/// Put `row`'s vacation reply where its server keeps one: with its rules in its Sieve script
/// ([`push`]), or set on its JMAP or Graph server. In a task of the window's, saying only a
/// failure, in `said`.
fn push_away(row: AccountRow, mut said: Said) {
    match reach_away(&row.plan) {
        Ok(AwayServer::Sieve) => return push(row, said),
        Ok(AwayServer::Jmap | AwayServer::Graph) => {}
        // Nowhere to put one: the page offers no switch for such an account.
        Err(why) => {
            log::debug!("{}: no reply to put on a server: {why}", row.address);
            return;
        }
    }
    let client = mail_ui_kit::live::client();
    let set = try_consume_context::<AwaySetter>()
        .unwrap_or_else(AwaySetter::server)
        .0;
    spawn(async move {
        let Err(failed) = set_away(&client, &row, &set, jiff::Timestamp::now()).await else {
            return;
        };
        said.set(Some(Err(copy::errors::not_on_server(&failed))));
    });
}
