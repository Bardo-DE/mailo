//! The Rules page as drawn: the list of rules by name with their switches, a rule's page with a
//! condition refused as it is typed, a save that puts the rules on the server through a test's
//! server and says only a failure, the menu that moves a rule, the provider with no server to put
//! rules on, every class styled, and files of it to look at.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use ui_components::prelude::*;

use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use mail_core::client::testing::{Store, server_refused};
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::rules::server::{Refusal, ServerCopy};
use mail_proto::sieve::{Compiled, Pushed, SieveCaps, SieveOutcome, VacationPlaced};

use crate::settings::rules::RulesPage;
use crate::settings::rules::list::RunProgress;
use crate::settings::rules::server::{AwaySetter, Pusher, reach};
use crate::settings::rules::work::{self, Draft};
use crate::ui::fixtures::{
    Seen, acct_account, click, dispatching, drain_seen, rebuild_into, right_click, type_into,
};
use crate::ui::settings_tests::rules_away::{answering, own_server};
use mail_ui_kit::data::{AccountRow, account_rows};
use mail_ui_kit::files::Phase;
use mail_ui_kit::view::{RuleStart, RulesAt, Shell};
use mail_ui_model::copy;

/// The first render, then the ones after it, keeping every attribute they set: what floats in
/// the UI kit's overlay, and a page the stack pushes, are drawn the frames after the one that asked
/// for them, on the UI kit's clock. Waits too for a push in its task to land.
async fn landed(dom: &mut VirtualDom, mut seen: Seen) -> Seen {
    for _ in 0..40 {
        let quiet = std::time::Duration::from_millis(150);
        if !crate::ui::fixtures::work_within(dom, quiet).await {
            break;
        }
        dom.render_immediate(&mut seen);
    }
    seen.merge(drain_seen(dom))
}

/// Render until the page is back at the list of rules, which is after a save has landed.
async fn saved(dom: &mut VirtualDom) {
    crate::ui::fixtures::settle_until(
        dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        |dom| dioxus_ssr::render(dom).contains(copy::controls::NEW_RULE),
    )
    .await;
}

/// The page on `account` with its pane at `at`, a rule's page over the rules; Settings' Vacation
/// Reply page instead, for `vacation`.
#[component]
fn Page(account: Option<AccountId>, at: RulesAt, #[props(default)] vacation: bool) -> Element {
    let shell = use_signal(|| {
        let rules = PanePath::new(RulesAt::List);
        Shell {
            rules_pane: match at {
                RulesAt::List => rules,
                at => rules.pushed(at),
            },
            settings_account: account,
            ..Shell::default()
        }
    });
    mail_ui_kit::motion::use_motion();
    // Inside a the UI kit root, as the window has it: the menus float in its overlay, and a toast is
    // said through the window's host.
    rsx! {
        Ds {
            appearance: Appearance::default(),
            material: Material::Window,
            stylesheet: ui_components::assembly::ds::Inject::Host,
            if vacation {
                crate::settings::rules::VacationPage { shell }
            } else {
                RulesPage { shell }
            }
            mail_ui_kit::motion::Toast { shell }
        }
    }
}

/// The page on `account`'s rules, its pushes through `push`.
fn sheet(store: &Arc<Store>, account: AccountId, push: Pusher) -> VirtualDom {
    sheet_at(store, account, push, RulesAt::List)
}

/// The page on `account`, its pane at `at`.
fn sheet_at(store: &Arc<Store>, account: AccountId, push: Pusher, at: RulesAt) -> VirtualDom {
    let props = PageProps {
        account: Some(account),
        at,
        vacation: false,
    };
    VirtualDom::new_with_props(Page, props)
        .with_root_context(crate::ui::fixtures::client(store))
        .with_root_context(push)
}

/// Settings' Vacation Reply page on `account`, its pushes through `push`.
fn vacation_sheet(store: &Arc<Store>, account: AccountId, push: Pusher) -> VirtualDom {
    let props = PageProps {
        account: Some(account),
        at: RulesAt::List,
        vacation: true,
    };
    VirtualDom::new_with_props(Page, props)
        .with_root_context(crate::ui::fixtures::client(store))
        .with_root_context(push)
}

/// A pusher that counts, and answers as a server that installed the script.
fn counting() -> (Pusher, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    (Pusher(answering(calls.clone())), calls)
}

/// The opening tag of the element carrying `attribute`.
fn tag<'a>(page: &'a str, attribute: &str) -> &'a str {
    let at = page
        .find(attribute)
        .unwrap_or_else(|| panic!("no {attribute}: {page}"));
    let start = page[..at].rfind('<').unwrap();
    let end = at + page[at..].find('>').unwrap();
    &page[start..end]
}

/// Two rules on `account`, the second switched off.
async fn two_rules(store: &Arc<Store>, account: AccountId) {
    for (name, query, actions) in [
        (
            "Bills",
            "from:bank.example subject:statement",
            vec![RuleAction::Label("Bills".to_owned()), RuleAction::MarkRead],
        ),
        (
            "Newsletters",
            "from:news@example.com -is:starred",
            vec![RuleAction::Archive],
        ),
    ] {
        let draft = Draft {
            name: name.to_owned(),
            query: query.to_owned(),
            actions,
            ..Draft::blank()
        };
        work::save(
            &crate::ui::fixtures::client(store),
            account.clone(),
            &draft,
            &jiff::tz::TimeZone::UTC,
        )
        .await
        .unwrap();
    }
    let off = work::listed(&crate::ui::fixtures::client(store), account)
        .await
        .unwrap()
        .pop()
        .unwrap()
        .rule;
    work::switch(
        &crate::ui::fixtures::client(store),
        &off,
        RuleState::Disabled,
    )
    .await
    .unwrap();
}

async fn names(store: &Arc<Store>, account: AccountId) -> Vec<String> {
    work::listed(&crate::ui::fixtures::client(store), account)
        .await
        .unwrap()
        .into_iter()
        .map(|listed| listed.rule.name)
        .collect()
}

#[tokio::test]
async fn a_condition_the_rules_cannot_read_says_why_and_save_is_refused() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::seeded().await;
    let (push, _) = counting();
    let mut dom = sheet(&store, acct_account(), push);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    let opened = click(&mut dom, seen.one("aria-label", copy::controls::NEW_RULE));
    let opened = landed(&mut dom, opened).await;
    // A new rule opens on one From row, which Save waits on until it has a value.
    let page = dioxus_ssr::render(&dom);
    let save = format!("aria-label=\"{}\"", copy::aria::SAVE_RULE);
    assert!(
        tag(&page, &save).contains("disabled"),
        "{}",
        tag(&page, &save)
    );
    let text = click(
        &mut dom,
        opened.one("aria-label", copy::controls::EDIT_AS_TEXT),
    );
    let text = landed(&mut dom, text).await;
    let query = text.one("aria-placeholder", "from:bank.example subject:statement");

    type_into(&mut dom, query, "frm:ada");
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("Rules don’t know “frm:”."),
        "the refusal is not said: {page}"
    );
    assert!(
        tag(&page, &save).contains("disabled"),
        "Save is offered for a condition no rule can read: {}",
        tag(&page, &save)
    );

    // Read, Save is back, nothing is said under the field, and the rows can hold it again.
    type_into(&mut dom, query, "from:ada");
    let page = dioxus_ssr::render(&dom);
    assert!(!tag(&page, &save).contains("disabled"), "{page}");
    assert!(
        !tag(
            &page,
            &format!("aria-label=\"{}\"", copy::controls::EDIT_AS_CONDITIONS)
        )
        .contains("disabled"),
        "{page}"
    );
    assert!(
        crate::ui::fixtures::client(&store)
            .stored()
            .rules(acct_account())
            .await
            .unwrap()
            .is_empty(),
        "typing kept a rule"
    );
}

/// Rules is nested: the account's rules at its root, New Rule pushes a rule's page over them, and
/// back comes back.
#[tokio::test]
async fn rules_open_on_the_account_s_and_nest_a_rule() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    two_rules(&store, row.id.clone()).await;
    let (push, _) = counting();
    let mut dom = sheet(&store, row.id, push);
    let rules = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("Bills"), "{page}");

    let new = click(&mut dom, rules.one("id", "rules-pane-new"));
    let rule = landed(&mut dom, new).await;
    assert!(dioxus_ssr::render(&dom).contains(copy::aria::SAVE_RULE));

    let back = click(&mut dom, rule.one("id", "rules-pane-back-detail"));
    let _ = landed(&mut dom, back).await;
    let page = dioxus_ssr::render(&dom);
    assert!(!page.contains(copy::aria::SAVE_RULE), "{page}");
    assert!(page.contains("Bills"), "{page}");
}

#[tokio::test]
async fn saving_a_rule_puts_the_rules_on_the_server_and_goes_back_to_the_list() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    let (push, calls) = counting();
    let mut dom = sheet_at(&store, row.id.clone(), push, RulesAt::New(RuleStart::Blank));
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    type_into(&mut dom, seen.one("aria-placeholder", "Bills"), "Bank");
    // The From row a new rule opens on.
    type_into(
        &mut dom,
        seen.one("aria-label", copy::fields::FROM),
        "bank.example",
    );
    // An action, from the menu the Add button opens.
    let opened = click(&mut dom, seen.one("aria-label", copy::controls::ADD_ACTION));
    let opened = landed(&mut dom, opened).await;
    crate::ui::fixtures::pick_named(&mut dom, &opened, "Archive").await;
    assert_eq!(calls.load(Ordering::SeqCst), 0, "pushed before a save");

    click(&mut dom, seen.one("aria-label", copy::aria::SAVE_RULE));
    saved(&mut dom).await;
    assert_eq!(
        names(&store, row.id.clone()).await,
        ["Bank"],
        "the rule was not kept"
    );
    assert_eq!(
        work::listed(&crate::ui::fixtures::client(&store), row.id.clone())
            .await
            .unwrap()[0]
            .when,
        "from:bank.example",
        "the row was not written as the condition"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the save was not pushed");
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(copy::controls::NEW_RULE),
        "it did not go back to the list: {page}"
    );
    // A push that worked says nothing.
    assert!(!page.contains("the server now runs"), "{page}");
}

/// Two conditions, any of which will do, and an action that notifies: kept as an either-or,
/// and the action as picked.
#[tokio::test]
async fn a_rule_can_match_any_of_its_conditions_and_notify() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    let (push, _) = counting();
    let mut dom = sheet_at(&store, row.id.clone(), push, RulesAt::New(RuleStart::Blank));
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    type_into(&mut dom, seen.one("aria-placeholder", "Bills"), "Boss");
    type_into(
        &mut dom,
        seen.one("aria-label", copy::fields::FROM),
        "boss@example.test",
    );
    let added = click(
        &mut dom,
        seen.one("aria-label", copy::controls::ADD_CONDITION),
    );
    let added = landed(&mut dom, added).await;
    type_into(
        &mut dom,
        added.one("aria-label", copy::fields::SUBJECT),
        "urgent",
    );
    let joined = landed(&mut dom, Seen::default()).await.onto(added);
    // Any: the second segment of the Match control.
    click(
        &mut dom,
        joined.after("aria-label", copy::fields::MATCHES, "aria-checked")[1],
    );
    let opened = click(&mut dom, seen.one("aria-label", copy::controls::ADD_ACTION));
    let opened = landed(&mut dom, opened).await;
    crate::ui::fixtures::pick_named(&mut dom, &opened, copy::menus::RULE_NOTIFY).await;

    click(&mut dom, seen.one("aria-label", copy::aria::SAVE_RULE));
    saved(&mut dom).await;
    let listed = work::listed(&crate::ui::fixtures::client(&store), row.id)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1, "the rule was not kept");
    assert_eq!(listed[0].when, "from:boss@example.test OR subject:urgent");
    assert_eq!(listed[0].rule.actions, [RuleAction::Notify]);
}

#[tokio::test]
async fn a_push_the_server_refuses_is_said_at_the_head_of_the_page() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    two_rules(&store, row.id.clone()).await;
    let refusing = Pusher(Arc::new(|_, _, _| {
        Box::pin(async { Err("the server is down".to_owned()) })
    }));
    let mut dom = sheet(&store, row.id.clone(), refusing);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    // Bills' switch: the first of the list's, in paint order.
    click(&mut dom, seen.fixed("role", "switch")[0]);
    landed(&mut dom, Seen::default()).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(&copy::errors::not_on_server("the server is down")),
        "the failure is not said: {page}"
    );
    assert_eq!(
        work::listed(&crate::ui::fixtures::client(&store), row.id)
            .await
            .unwrap()[0]
            .rule
            .state,
        RuleState::Disabled,
        "the switch was not kept here"
    );
}

#[tokio::test]
async fn a_server_that_runs_another_script_is_said_to_run_none_of_the_rules() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    two_rules(&store, row.id.clone()).await;
    let refused = Pusher(Arc::new(|_, _, _| {
        Box::pin(async {
            Ok(Pushed {
                compiled: Compiled {
                    script: String::new(),
                    mapped: vec!["Bills".to_owned()],
                    local_only: Vec::new(),
                    vacation: VacationPlaced::Absent,
                },
                outcome: SieveOutcome::Refused {
                    caps: SieveCaps::default(),
                    active: "theirs".to_owned(),
                },
            })
        })
    }));
    let mut dom = sheet(&store, row.id.clone(), refused);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    click(&mut dom, seen.fixed("role", "switch")[0]);
    landed(&mut dom, Seen::default()).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(&copy::errors::other_script_runs("theirs")),
        "a rule that does not run is not said to: {page}"
    );
}

#[tokio::test]
async fn the_list_names_each_rule_with_its_switch_and_its_menu_moves_it() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    two_rules(&store, row.id.clone()).await;
    let (push, calls) = counting();
    let mut dom = sheet(&store, row.id.clone(), push);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    let page = dioxus_ssr::render(&dom);
    let bills = page.find(">Bills<").expect(&page);
    let news = page.find(">Newsletters<").expect(&page);
    assert!(bills < news, "not in the order they run");
    assert!(
        !page.contains("from:bank.example"),
        "the list says more than the name: {page}"
    );
    // A switch per rule, in the order they run: Bills on, Newsletters off.
    let switches: Vec<&str> = page
        .split('<')
        .filter(|tag| tag.contains("role=\"switch\""))
        .collect();
    assert_eq!(switches.len(), 2, "a switch per rule: {page}");
    assert!(
        switches[0].contains("aria-checked=\"true\""),
        "{}",
        switches[0]
    );
    assert!(
        switches[1].contains("aria-checked=\"false\""),
        "{}",
        switches[1]
    );

    // Right-click Bills: Move Down, and the order on the page is the order in the store.
    let bills_row = seen.one(
        "id",
        &crate::settings::rules::row_id(RulesAt::Rule(
            work::listed(&crate::ui::fixtures::client(&store), row.id.clone())
                .await
                .unwrap()[0]
                .rule
                .id,
        ))
        .unwrap(),
    );
    let opened = right_click(&mut dom, bills_row);
    let opened = landed(&mut dom, opened).await;
    let menu = crate::ui::fixtures::menu_names(&dioxus_ssr::render(&dom));
    assert_eq!(
        menu,
        [copy::menus::MOVE_DOWN, copy::menus::DELETE_RULE],
        "the first rule cannot move up"
    );
    crate::ui::fixtures::pick_named(&mut dom, &opened, copy::menus::MOVE_DOWN).await;
    landed(&mut dom, Seen::default()).await;
    assert_eq!(names(&store, row.id).await, ["Newsletters", "Bills"]);
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.find(">Newsletters<") < page.find(">Bills<"),
        "the move is not drawn"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the move was not pushed");
}

#[tokio::test]
async fn a_provider_without_sieve_keeps_rules_here_and_says_nothing_of_a_server() {
    dispatching();
    let built = crate::ui::fixtures::work().await;
    let row = account_rows(&crate::ui::fixtures::client(&built.store))
        .await
        .into_iter()
        .find(|row| reach(&row.plan).is_err())
        .expect("the Work Space has a Google account");
    two_rules(&built.store, row.id.clone()).await;
    let (push, calls) = counting();
    let mut dom = sheet(&built.store, row.id.clone(), push);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    click(&mut dom, seen.fixed("role", "switch")[0]);
    landed(&mut dom, Seen::default()).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "a server without rules was asked"
    );
    let page = dioxus_ssr::render(&dom);
    assert!(!page.contains("server"), "a server is mentioned: {page}");
    // One line says they run only while mailo is open.
    assert!(page.contains(copy::status::RULES_RUN_HERE), "{page}");

    let mut away = vacation_sheet(&built.store, row.id, counting().0);
    {
        let first = rebuild_into(&mut away);
        landed(&mut away, first).await
    };
    // Its switch is there, greyed: there is nothing to turn on, and nothing is said.
    let page = dioxus_ssr::render(&away);
    let switch = page
        .match_indices("role=\"switch\"")
        .map(|(at, _)| {
            &page[page[..at].rfind('<').unwrap_or(0)..at + page[at..].find('>').unwrap_or(0)]
        })
        .next()
        .unwrap_or_else(|| panic!("no switch: {page}"));
    assert!(
        switch.contains("disabled"),
        "the switch can be turned on: {switch}"
    );
    assert!(!page.contains("No vacation reply here"), "{page}");
}

/// A JMAP account: its reply is the server's own `VacationResponse`, set there, not in a script.
async fn jmap_account(store: &Arc<Store>) -> AccountRow {
    let account =
        mail_domain::id::account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000d1"));
    let preset = presets::jmap(
        "me@jmap.example",
        "https://jmap.example/.well-known/jmap".parse().unwrap(),
        HttpAuth::Basic,
    );
    crate::ui::settings_tests::rules_away::seeded(store, account, &preset.plan).await
}

#[tokio::test]
async fn a_jmap_account_s_reply_is_set_on_its_server_and_no_script_is_pushed() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = jmap_account(&store).await;
    let kept = mail_logic::rules::server::vacation_for(
        &crate::settings::rules::server::configured(
            &crate::ui::fixtures::client(&store),
            &row,
            jiff::Timestamp::now(),
        )
        .await,
        "Away",
        "Back on Monday.",
        7,
        DateRange::default(),
    );
    crate::ui::fixtures::client(&store)
        .stored()
        .put_vacation(row.id.clone(), Some(&kept), jiff::Timestamp::now())
        .await
        .unwrap();
    let (pusher, pushed) = counting();
    let set = Arc::new(AtomicUsize::new(0));
    let setter = AwaySetter(Arc::new({
        let set = set.clone();
        move |client: mail_core::client::Client, account: mail_logic::accounts::Configured| {
            set.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                // The switch kept the reply off here first, and that is what the server is given.
                assert_eq!(
                    client.stored().vacation(account.id.clone()).await.unwrap(),
                    None
                );
                Ok(())
            })
        }
    }));
    let mut dom = vacation_sheet(&store, row.id.clone(), pusher).with_root_context(setter);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    // The reply is on; its switch turns it off.
    click(&mut dom, seen.fixed("role", "switch")[0]);
    landed(&mut dom, Seen::default()).await;
    assert_eq!(set.load(Ordering::SeqCst), 1, "not set on the server");
    assert_eq!(pushed.load(Ordering::SeqCst), 0, "a script was pushed");
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains(&copy::errors::not_on_server("")),
        "a failure is said: {page}"
    );
}

/// A reply switched off is taken off its server though another account's page is shown at once.
#[tokio::test]
async fn a_reply_switched_off_reaches_its_server_when_the_account_is_turned_from() {
    #[component]
    fn Turned(first: AccountId, then: AccountId) -> Element {
        let mut shell = use_signal(|| Shell {
            settings_account: Some(first),
            ..Shell::default()
        });
        mail_ui_kit::motion::use_motion();
        rsx! {
            Ds {
                appearance: Appearance::default(),
                material: Material::Window,
                stylesheet: ui_components::assembly::ds::Inject::Host,
                button {
                    id: "turn".to_owned(),
                    onclick: move |_| shell.write().settings_account = Some(then.clone()),
                }
                crate::settings::rules::VacationPage { shell }
            }
        }
    }
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = jmap_account(&store).await;
    let other = own_server(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let configured =
        crate::settings::rules::server::configured(&client, &row, jiff::Timestamp::now()).await;
    let kept = mail_logic::rules::server::vacation_for(
        &configured,
        "Away",
        "Back on Monday.",
        7,
        DateRange::default(),
    );
    client
        .stored()
        .put_vacation(row.id.clone(), Some(&kept), jiff::Timestamp::now())
        .await
        .unwrap();
    let (pusher, _) = counting();
    let set = Arc::new(std::sync::Mutex::new(Vec::new()));
    let setter = AwaySetter(Arc::new({
        let set = set.clone();
        move |_: mail_core::client::Client, account: mail_logic::accounts::Configured| {
            set.lock().unwrap().push(account.id);
            Box::pin(async { Ok(()) })
        }
    }));
    let props = TurnedProps {
        first: row.id.clone(),
        then: other.id,
    };
    let mut dom = VirtualDom::new_with_props(Turned, props)
        .with_root_context(client)
        .with_root_context(pusher)
        .with_root_context(setter);
    let first = rebuild_into(&mut dom);
    let seen = landed(&mut dom, first).await;
    // Both presses come before anything they started has run.
    click(&mut dom, seen.fixed("role", "switch")[0]);
    click(&mut dom, seen.one("id", "turn"));
    landed(&mut dom, Seen::default()).await;
    assert_eq!(*set.lock().unwrap(), [row.id], "the server was not told");
}

/// Switching the reply off says nothing to a server that was never told of one: a reply set
/// elsewhere stays, as `mailo vacation off` leaves it.
#[tokio::test]
async fn switching_off_a_reply_that_was_never_kept_here_sets_nothing_on_the_server() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = jmap_account(&store).await;
    let (pusher, pushed) = counting();
    let set = Arc::new(AtomicUsize::new(0));
    let setter = AwaySetter(Arc::new({
        let set = set.clone();
        move |_: mail_core::client::Client, _: mail_logic::accounts::Configured| {
            set.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
    }));
    let mut dom = vacation_sheet(&store, row.id.clone(), pusher).with_root_context(setter);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    // Off as it ships: the switch turns the form on, and turning it off again keeps nothing.
    let switch = seen.fixed("role", "switch")[0];
    click(&mut dom, switch);
    landed(&mut dom, Seen::default()).await;
    click(&mut dom, switch);
    landed(&mut dom, Seen::default()).await;
    assert_eq!(
        set.load(Ordering::SeqCst),
        0,
        "a reply set elsewhere was switched off"
    );
    assert_eq!(pushed.load(Ordering::SeqCst), 0, "a script was pushed");
}

/// A reply switched off whose server was not told is owed to it: the page says it may still be
/// replying, and switching it off again tells the server again.
#[tokio::test]
async fn switching_off_again_tells_a_server_that_did_not_hear() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = jmap_account(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let configured =
        crate::settings::rules::server::configured(&client, &row, jiff::Timestamp::now()).await;
    let kept = mail_logic::rules::server::vacation_for(
        &configured,
        "Away",
        "Back on Monday.",
        7,
        DateRange::default(),
    );
    client
        .stored()
        .put_vacation(row.id.clone(), Some(&kept), jiff::Timestamp::now())
        .await
        .unwrap();
    let (pusher, _) = counting();
    let set = Arc::new(AtomicUsize::new(0));
    let setter = AwaySetter(Arc::new({
        let set = set.clone();
        move |_: mail_core::client::Client, _: mail_logic::accounts::Configured| {
            set.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err("offline".to_owned()) })
        }
    }));
    let mut dom = vacation_sheet(&store, row.id.clone(), pusher).with_root_context(setter);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    let switch = seen.fixed("role", "switch")[0];
    click(&mut dom, switch);
    landed(&mut dom, Seen::default()).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(copy::status::replying::OFF_NOT_SENT),
        "the page claims a plain Off: {page}"
    );
    // On, which keeps nothing by itself, and off again.
    click(&mut dom, switch);
    landed(&mut dom, Seen::default()).await;
    click(&mut dom, switch);
    landed(&mut dom, Seen::default()).await;
    assert_eq!(
        set.load(Ordering::SeqCst),
        2,
        "the server was not told again"
    );
}

/// The sidebar foot's moon, alone.
#[component]
fn Moon() -> Element {
    let shell = use_signal(Shell::default);
    rsx! {
        Ds {
            appearance: Appearance::default(),
            material: Material::Window,
            stylesheet: ui_components::assembly::ds::Inject::Host,
            mail_ui_kit::vacation_mark::VacationMark { shell }
        }
    }
}

/// A reply kept here that its server refused is not shown as replying: the page and the moon say
/// the server is not, and why.
#[tokio::test]
async fn a_reply_the_server_refused_is_said_to_be_on_only_here() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = jmap_account(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let configured =
        crate::settings::rules::server::configured(&client, &row, jiff::Timestamp::now()).await;
    let kept = mail_logic::rules::server::vacation_for(
        &configured,
        "Away",
        "Back on Monday.",
        7,
        DateRange::default(),
    );
    client
        .stored()
        .put_vacation(row.id.clone(), Some(&kept), jiff::Timestamp::now())
        .await
        .unwrap();
    server_refused(
        &store,
        &row.id,
        ServerCopy::Reply,
        Refusal::Said("forbidden".to_owned()),
    )
    .await;

    let (pusher, _) = counting();
    let mut dom = vacation_sheet(&store, row.id.clone(), pusher);
    let first = rebuild_into(&mut dom);
    landed(&mut dom, first).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(copy::status::replying::ON_NOT_SENT) && page.contains("forbidden"),
        "{page}"
    );
    assert!(!page.contains(copy::status::replying::UNTIL_OFF), "{page}");

    let mut moon = VirtualDom::new(Moon).with_root_context(client);
    let first = rebuild_into(&mut moon);
    landed(&mut moon, first).await;
    let page = dioxus_ssr::render(&moon);
    assert!(page.contains("data-reply-unsent"), "{page}");
    assert!(page.contains("forbidden"), "{page}");
}

#[tokio::test]
async fn rules_the_server_refused_are_said_under_the_list_with_why() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    two_rules(&store, row.id.clone()).await;
    server_refused(
        &store,
        &row.id,
        ServerCopy::Rules,
        Refusal::OtherScript("webmail".to_owned()),
    )
    .await;
    let (pusher, _) = counting();
    let mut dom = sheet(&store, row.id.clone(), pusher);
    let first = rebuild_into(&mut dom);
    landed(&mut dom, first).await;
    let page = dioxus_ssr::render(&dom);
    let why = copy::status::server_refused(&Refusal::OtherScript("webmail".to_owned()));
    // Part of the line either side of the apostrophe and quotes, which the page may escape.
    assert!(
        page.contains("have these rules yet") && page.contains("webmail"),
        "{why}: {page}"
    );
}

/// "Run on existing mail" in each phase it passes through.
#[component]
fn Phases() -> Element {
    rsx! {
        for phase in [
            Phase::Running { done: 200, of: 1204 },
            Phase::Finished("“Bills” looked at 1204 messages and acted on 12.".to_owned()),
            Phase::Failed("It stopped before it finished.".to_owned()),
        ] {
            OnePhase { phase }
        }
    }
}

#[component]
fn OnePhase(phase: Phase) -> Element {
    let phase = use_signal(|| phase);
    rsx! { RunProgress { phase, name: "Bills".to_owned() } }
}

/// Delete Rule says so in a toast with an Undo, and the Undo puts the rule back as it was: its
/// name, its place in the order and its switch.
#[tokio::test]
async fn undo_puts_a_deleted_rule_back_as_it_was() {
    deleted_then(|dom, motion| {
        // The toast's Undo, as its button calls it.
        let toasts = motion.toasts.peek().expect("the window's toast host");
        dom.in_scope(ScopeId::APP, || toasts.on_restore.call(()));
    })
    .await;
}

/// ⌘Z puts a deleted rule back too: it is what was done last.
#[tokio::test]
async fn the_undo_key_puts_a_deleted_rule_back() {
    use mail_ui_kit::motion::Follow;
    deleted_then(|dom, _| {
        dom.in_scope(ScopeId::APP, || {
            // Plain words said since take its toast down, and not what ⌘Z takes back.
            mail_ui_kit::motion::tell("Saved to Downloads".to_owned(), Follow::Nothing);
            let shell = Signal::new(Shell::default());
            assert!(mail_ui_kit::motion::key("z", true, false, shell));
        });
    })
    .await;
}

async fn deleted_then(undo: impl FnOnce(&mut VirtualDom, mail_ui_kit::motion::Motion)) {
    use mail_ui_kit::motion::{Follow, Motion, Restore};
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    two_rules(&store, row.id.clone()).await;
    let before = crate::ui::fixtures::client(&store)
        .stored()
        .rules(row.id.clone())
        .await
        .unwrap();
    let (push, _) = counting();
    let mut dom = sheet(&store, row.id.clone(), push);
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    let news = work::listed(&crate::ui::fixtures::client(&store), row.id.clone())
        .await
        .unwrap()[1]
        .rule
        .id;
    let news_row = seen.one(
        "id",
        &crate::settings::rules::row_id(RulesAt::Rule(news)).unwrap(),
    );
    let opened = right_click(&mut dom, news_row);
    let opened = landed(&mut dom, opened).await;
    crate::ui::fixtures::pick_named(&mut dom, &opened, copy::menus::DELETE_RULE).await;
    landed(&mut dom, Seen::default()).await;
    assert_eq!(names(&store, row.id.clone()).await, ["Bills"]);
    assert!(
        !dioxus_ssr::render(&dom).contains(">Newsletters<"),
        "the deleted rule is still listed"
    );
    let motion = dom.in_scope(ScopeId::APP, consume_context::<Motion>);
    let offered = motion
        .toast
        .peek()
        .clone()
        .map(|said| (said.text, said.follow));
    assert!(
        matches!(
            &offered,
            Some((text, Follow::Restore(Restore::Rule(rule))))
                if text == "Deleted the rule \u{201c}Newsletters\u{201d}" && rule.name == "Newsletters"
        ),
        "{offered:?}"
    );

    undo(&mut dom, motion);
    landed(&mut dom, Seen::default()).await;
    assert_eq!(
        crate::ui::fixtures::client(&store)
            .stored()
            .rules(row.id)
            .await
            .unwrap(),
        before
    );
    assert!(
        dioxus_ssr::render(&dom).contains(">Newsletters<"),
        "the rule is back in the store and not on the page"
    );
}

/// A rule that replies says how many days it leaves before it answers one sender again, four
/// by default and kept as typed; a rule that does not reply has no such field.
#[tokio::test]
async fn a_replying_rule_has_the_days_between_answers() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let mut ids = Vec::new();
    for (name, actions) in [
        ("Away", vec![RuleAction::Reply("Away".to_owned())]),
        ("Filed", vec![RuleAction::Archive]),
    ] {
        let draft = Draft {
            name: name.to_owned(),
            query: "from:boss@example.test".to_owned(),
            actions,
            ..Draft::blank()
        };
        ids.push(
            work::save(&client, row.id.clone(), &draft, &jiff::tz::TimeZone::UTC)
                .await
                .unwrap()
                .id,
        );
    }
    assert_eq!(
        work::listed(&client, row.id.clone()).await.unwrap()[0]
            .rule
            .reply_days,
        4
    );

    let (push, _) = counting();
    let mut dom = sheet_at(&store, row.id.clone(), push, RulesAt::Rule(ids[0]));
    let seen = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await
    };
    type_into(&mut dom, seen.one("aria-placeholder", "4"), "9");
    click(&mut dom, seen.one("aria-label", copy::aria::SAVE_RULE));
    // The save is a task of the page's: wait for it to be in the store, not for the page to rest.
    let days_of = async |client: &mail_core::client::Client| {
        let kept = work::listed(client, row.id.clone()).await.unwrap();
        kept.iter()
            .find(|l| l.rule.id == ids[0])
            .map(|l| l.rule.reply_days)
    };
    crate::ui::fixtures::settle_until_read(
        &mut dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(50),
        std::time::Duration::from_secs(10),
        async |_| days_of(&client).await == Some(9),
    )
    .await;
    assert_eq!(days_of(&client).await, Some(9), "the days were not kept");

    let (push, _) = counting();
    let mut dom = sheet_at(&store, row.id.clone(), push, RulesAt::Rule(ids[1]));
    let page = {
        let first = rebuild_into(&mut dom);
        landed(&mut dom, first).await;
        dioxus_ssr::render(&dom)
    };
    assert!(
        !page.contains(copy::fields::REPLY_AGAIN_AFTER),
        "an archive rule has no days"
    );
}

/// With no rules yet some are suggested; one opens filled in, is kept as it stands, and the list
/// then says what it does and suggests nothing more.
#[tokio::test]
async fn a_suggested_rule_opens_filled_in_and_is_kept_as_it_stands() {
    use mail_ui_kit::view::Suggestion;
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    let mut dom = sheet(&store, row.id.clone(), counting().0);
    let first = rebuild_into(&mut dom);
    let seen = landed(&mut dom, first).await;
    let open = seen.one(
        "id",
        &crate::settings::rules::suggest::row_id(Suggestion::Newsletters),
    );
    click(&mut dom, open);
    let seen = landed(&mut dom, Seen::default()).await;
    let save = *seen
        .all("aria-label", copy::aria::SAVE_RULE)
        .last()
        .expect("Save Rule");
    click(&mut dom, save);
    saved(&mut dom).await;
    let kept = work::listed(&crate::ui::fixtures::client(&store), row.id)
        .await
        .unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].rule.name, copy::suggest::NEWSLETTERS_LABEL);
    assert_eq!(
        kept[0].rule.actions,
        [
            RuleAction::Label(copy::suggest::NEWSLETTERS_LABEL.to_owned()),
            RuleAction::Archive
        ]
    );
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(copy::fields::MAILING_LIST), "{page}");
    assert!(!page.contains(copy::suggest::NEWSLETTERS), "{page}");
}

/// A vacation reply that is off shows its fields, greyed, and turning it on frees them.
#[tokio::test]
async fn a_vacation_reply_that_is_off_shows_its_fields_greyed() {
    dispatching();
    let (store, _dir) = crate::ui::fixtures::empty().await;
    let row = own_server(&store).await;
    let mut dom = vacation_sheet(&store, row.id, counting().0);
    let first = rebuild_into(&mut dom);
    let seen = landed(&mut dom, first).await;
    // Subject, reply and addresses, each drawn, and how many take no typing.
    let fields = |dom: &VirtualDom| {
        let page = dioxus_ssr::render(dom);
        let drawn: Vec<bool> = page
            .split('<')
            .filter(|tag| {
                tag.contains("class=\"ds-text-field ") || tag.contains("class=\"ds-text-field\"")
            })
            .map(|tag| tag.contains("aria-disabled=\"true\""))
            .collect();
        drawn
    };
    assert_eq!(fields(&dom), [true; 3]);
    click(&mut dom, seen.fixed("role", "switch")[0]);
    landed(&mut dom, Seen::default()).await;
    assert_eq!(fields(&dom), [false; 3]);
}
