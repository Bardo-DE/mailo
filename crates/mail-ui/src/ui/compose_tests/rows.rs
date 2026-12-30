//! The header rows say only what is not the default (docs/design-language.md §2.1): a new message
//! is Subject, To, the body and the foot; every other row is drawn while its choice is set and goes
//! when it is set back, and every choice is one step away under Send ▾ or ⋯. Rows are found by
//! their `data-row`, controls by their accessible names.

use super::*;
use crate::compose::composer::foot::{Picked, options, pick};
use crate::compose::composer::page::Float;
use crate::compose::composer::protection;
use crate::compose::composer::receipt;
use crate::compose::composer::remind;
use crate::ui::fixtures::seeded;
use mail_ui_kit::lines::List;
use ui_components::components::menus::item::item::MenuItem as Line;

/// Every row a choice or a list can draw, by its `data-row`.
const OPTIONAL: [&str; 10] = [
    "from", "cc", "bcc", "sends", "remind", "security", "receipt", "delivery", "priority",
    "attached",
];

fn row(name: &str) -> String {
    format!("data-row=\"{name}\"")
}

/// The names of a menu's top lines: a command's title, a submenu's, `—` for a rule.
fn titles(items: &[Line<String>]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            Line::Item { title, .. } | Line::Submenu { title, .. } => title.clone(),
            Line::Separator => "—".to_owned(),
            Line::Header(title) => format!("# {title}"),
            Line::Info { title, .. } => format!("i {title}"),
            Line::Swatches(row) => format!("o {}", row.title),
        })
        .collect()
}

#[tokio::test]
async fn a_new_message_draws_subject_to_the_body_and_the_foot_and_nothing_else() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let (mut window, _seen) = Window::open(crate::ui::fixtures::client(&store), draft, None).await;
    let markup = window.render();
    assert!(markup.contains("c-title"), "no subject:\n{markup}");
    assert!(markup.contains(&row("to")), "no To row:\n{markup}");
    for name in OPTIONAL {
        assert!(
            !markup.contains(&row(name)),
            "a new message draws {name}:\n{markup}"
        );
    }
    // No status, no second home for keeping or deleting the draft, no emoji or plain-text button,
    // and Remind is nowhere but Send ▾, which is shut.
    for gone in [
        "Draft · ",
        r#"aria-label="Discard""#,
        r#"aria-label="Keep for later""#,
        r#"aria-label="Emoji""#,
        "Plain text",
        "Remind",
    ] {
        assert!(!markup.contains(gone), "{gone} is drawn:\n{markup}");
    }
    // The foot: Attach, Send ▾, and one filled button.
    for name in [
        mail_ui_model::copy::controls::ATTACH,
        mail_ui_model::copy::controls::SEND,
        mail_ui_model::copy::aria::MESSAGE_OPTIONS,
        "Add Cc",
        "Add Bcc",
    ] {
        assert!(
            markup.contains(&format!("aria-label=\"{name}\"")),
            "no {name}:\n{markup}"
        );
    }
    assert_eq!(
        markup.matches(r#"data-answers="return""#).count(),
        1,
        "one filled button:\n{markup}"
    );
    // Labels have no colons.
    assert!(!markup.contains("To:"), "{markup}");
}

/// One choice: how to set it, how to set it back, and the row it draws while set.
struct Choice {
    row: &'static str,
    set: fn(&mut Page),
    reset: fn(&mut Page),
}

#[tokio::test]
async fn setting_a_choice_draws_its_row_and_setting_it_back_removes_it() {
    let choices = [
        Choice {
            row: "sends",
            set: |page| {
                assert_eq!(pick(page, "later:tomorrow"), Picked::Done);
            },
            reset: |page| crate::compose::composer::props::pick_sends(page, "now"),
        },
        Choice {
            row: "remind",
            set: |page| {
                assert_eq!(pick(page, "remind:three-days"), Picked::Done);
            },
            reset: |page| remind::pick_remind(page, remind::OFF_KEY),
        },
        Choice {
            row: "security",
            set: |page| {
                assert_eq!(pick(page, "security:smime-sign"), Picked::Done);
            },
            reset: |page| protection::pick(page, "none"),
        },
        Choice {
            row: "receipt",
            set: |page| {
                assert_eq!(pick(page, receipt::KEY), Picked::Done);
            },
            reset: |page| receipt::pick_row(page, receipt::OFF_KEY),
        },
        Choice {
            row: "delivery",
            set: |page| {
                assert_eq!(pick(page, "delivery"), Picked::Done);
            },
            reset: |page| {
                assert_eq!(pick(page, "delivery"), Picked::Done);
            },
        },
        Choice {
            row: "priority",
            set: |page| {
                assert_eq!(pick(page, "priority:high"), Picked::Done);
            },
            reset: |page| {
                assert_eq!(pick(page, "priority:normal"), Picked::Done);
            },
        },
    ];
    for choice in choices {
        let (store, _dir) = seeded().await;
        let (mut window, _seen) = Window::open(
            crate::ui::fixtures::client(&store),
            fresh_draft(&store).await,
            None,
        )
        .await;
        let mut page = window.page();
        assert!(
            !window.render().contains(&row(choice.row)),
            "{}",
            choice.row
        );
        window.dom.in_runtime(|| (choice.set)(&mut page.write()));
        let markup = window.render();
        assert!(
            markup.contains(&row(choice.row)),
            "{} is not drawn:\n{markup}",
            choice.row
        );
        // Every other optional row stays away.
        for other in OPTIONAL.iter().filter(|other| **other != choice.row) {
            assert!(!markup.contains(&row(other)), "{} drew {other}", choice.row);
        }
        window.dom.in_runtime(|| (choice.reset)(&mut page.write()));
        let markup = window.render();
        assert!(
            !markup.contains(&row(choice.row)),
            "{} stayed:\n{markup}",
            choice.row
        );
    }
}

#[tokio::test]
async fn cc_and_bcc_are_drawn_once_added_or_while_someone_is_on_them() {
    for (list, name) in [(List::Cc, "cc"), (List::Bcc, "bcc")] {
        let (store, _dir) = seeded().await;
        let (mut window, _seen) = Window::open(
            crate::ui::fixtures::client(&store),
            fresh_draft(&store).await,
            None,
        )
        .await;
        let mut page = window.page();
        window.dom.in_runtime(|| page.write().reveal(list));
        let markup = window.render();
        assert!(markup.contains(&row(name)), "{name} once added:\n{markup}");
        let word = mail_ui_kit::lines::list_label(list);
        assert!(
            !markup.contains(&format!("aria-label=\"Add {word}\"")),
            "Add {word} is still offered:\n{markup}"
        );

        // A draft that already has someone on it opens with the row.
        let mut draft = fresh_draft(&store).await;
        let someone = Address {
            name: None,
            email: "sam@example.test".parse().unwrap(),
        };
        match list {
            List::Cc => draft.cc = vec![someone],
            _ => draft.bcc = vec![someone],
        }
        mail_core::client::testing::in_write!(store, |write| {
            mail_core::client::testing::core::compose::save(&mut write, &draft)
                .await
                .unwrap_or_else(|why| panic!("{why}"))
        });
        let (mut window, _seen) =
            Window::open(crate::ui::fixtures::client(&store), draft, None).await;
        assert!(
            window.render().contains(&row(name)),
            "{name} while someone is on it"
        );
    }
}

#[tokio::test]
async fn bcc_is_written_to_the_draft() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (window, _seen) = Window::open(client.clone(), draft.clone(), None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.typed_bcc = "hidden@example.test".to_owned();
        assert!(crate::compose::composer::recipients::commit_typed(
            &mut write,
            List::Bcc
        ));
    });
    {
        let _runtime = window.enter();
        crate::compose::composer::life::save_shown(&client, page, jiff::Timestamp::now())
            .await
            .unwrap_or_else(|why| panic!("{why}"));
    }
    let stored = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    let bcc: Vec<&str> = stored.bcc.iter().map(|one| one.email.as_str()).collect();
    assert_eq!(bcc, ["hidden@example.test"]);
    assert!(stored.to.is_empty() && stored.cc.is_empty());
}

#[tokio::test]
async fn from_is_drawn_only_with_more_than_one_address_to_send_from() {
    // The Work Space sends from several; the seeded store from one (the test above).
    let (markup, _root) = super::render::window_with(async |_, _| {}).await;
    assert!(markup.contains(&row("from")), "{markup}");
}

/// What Send ▾ lists for `page` at a fixed time.
fn listed(page: &Page, delivery_offered: bool) -> Vec<Line<String>> {
    options(
        page,
        at(0),
        &jiff::tz::TimeZone::UTC,
        mail_logic::when::HourCycle::H23,
        delivery_offered,
    )
}

#[test]
fn the_send_menu_holds_every_choice_once() {
    let page = page_of("");
    assert_eq!(
        titles(&listed(&page, true)),
        [
            mail_ui_model::copy::menus::SEND_LATER,
            mail_ui_model::copy::menus::REMIND_IF_NO_REPLY,
            "—",
            mail_ui_model::copy::menus::SECURITY,
            mail_ui_model::copy::menus::PRIORITY,
            mail_ui_model::copy::menus::REQUEST_READ_RECEIPT,
            mail_ui_model::copy::menus::REQUEST_DELIVERY_RECEIPT,
            "—",
            "Show Plain Text",
            mail_ui_model::copy::menus::SAVE_AS_TEMPLATE,
            "—",
            mail_ui_model::copy::menus::KEEP_FOR_LATER,
            mail_ui_model::copy::menus::DELETE_DRAFT,
        ]
    );
    // An account that cannot ask for a report is not offered the choice.
    assert!(
        !titles(&listed(&page, false))
            .contains(&mail_ui_model::copy::menus::REQUEST_DELIVERY_RECEIPT.to_owned()),
        "no Request Delivery Receipt where it does nothing"
    );
    let mut page = page;
    assert_eq!(pick(&mut page, "plain"), Picked::Done);
    assert_eq!(page.plain, crate::compose::composer::page::Fold::Open);
    assert_eq!(pick(&mut page, "keep"), Picked::Keep);
    assert_eq!(pick(&mut page, "delete"), Picked::Delete);
    assert_eq!(page.float, Float::Closed);
}

/// Send ▾ › Priority and Request Delivery Receipt: each pick is checked in the menu and lands on the
/// draft the page saves, and Normal and a second press take them back off.
#[test]
fn priority_and_a_delivery_receipt_are_picked_from_more_and_saved_on_the_draft() {
    let mut page = page_of("");
    let base = draft_of("");
    // What is checked under Priority ▸ and at the top of Send ▾ (Security's own choices aside).
    let checked = |page: &Page| -> Vec<String> {
        let on = |item: &Line<String>| match item {
            Line::Item { title, check, .. } if *check == Some(Check::On) => Some(title.clone()),
            _ => None,
        };
        listed(page, true)
            .iter()
            .flat_map(|item| match item {
                Line::Submenu {
                    title, children, ..
                } if title == mail_ui_model::copy::menus::PRIORITY => {
                    children.iter().filter_map(on).collect()
                }
                item => on(item).into_iter().collect::<Vec<_>>(),
            })
            .collect()
    };
    assert_eq!(
        checked(&page),
        [mail_ui_model::copy::menus::PRIORITY_NORMAL]
    );
    let before = page.edits;

    assert_eq!(pick(&mut page, "priority:high"), Picked::Done);
    assert_eq!(pick(&mut page, "delivery"), Picked::Done);
    assert_eq!(
        checked(&page),
        [
            mail_ui_model::copy::menus::PRIORITY_HIGH,
            mail_ui_model::copy::menus::REQUEST_DELIVERY_RECEIPT
        ]
    );
    assert_eq!(
        page.edits,
        before + 2,
        "the picks did not mark the page to save"
    );
    let saved = page.apply_to(&base, at(1));
    assert_eq!(saved.priority, Priority::High);
    assert_eq!(saved.delivery, DeliveryReport::Requested);

    assert_eq!(pick(&mut page, "priority:normal"), Picked::Done);
    assert_eq!(pick(&mut page, "delivery"), Picked::Done);
    let saved = page.apply_to(&base, at(2));
    assert_eq!(saved.priority, Priority::Normal);
    assert_eq!(saved.delivery, DeliveryReport::Unrequested);
    assert_eq!(page.float, Float::Closed);
}

#[tokio::test]
async fn delete_draft_can_be_taken_back() {
    let (store, _dir) = seeded().await;
    let mut draft = fresh_draft(&store).await;
    draft.subject = "Lunch on Friday".to_owned();
    mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::compose::save(&mut write, &draft)
            .await
            .unwrap_or_else(|why| panic!("{why}"))
    });
    let client = crate::ui::fixtures::client(&store);
    let (mut window, _seen) = Window::open(client.clone(), draft.clone(), None).await;
    let (page, shell, desk) = (window.page(), window.shell, window.desk);
    window.dom.in_scope(dioxus::core::ScopeId::APP, || {
        spawn(crate::compose::composer::delete_draft(page, shell, desk));
    });
    window.settled().await;
    assert!(
        client.stored().draft(draft.id).await.is_err(),
        "the draft is still there"
    );
    let entry = window
        .dom
        .in_runtime(|| {
            let mut shell = shell;
            shell.write().undo.pop()
        })
        .unwrap_or_else(|| panic!("nothing to take back"));
    for part in &entry {
        assert!(
            mail_core::client::testing::core::act::take_back(&store, part)
                .await
                .is_ok(),
            "{part:?}"
        );
    }
    let back = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("not back: {why}"));
    assert_eq!(back.subject, "Lunch on Friday");
}

/// What is typed that is not an address stays typed and marks its field, not the page; typing in
/// the field takes the mark off, and an address committed there leaves no mark.
#[tokio::test]
async fn what_is_not_an_address_marks_its_field() {
    use crate::compose::composer::recipients::{commit_typed, typed};
    let (store, _dir) = seeded().await;
    let held = held(page_of(""));
    let mut page = held.page;
    page.write().typed_to = "/".to_owned();
    assert!(!commit_typed(&mut page.write(), List::To));
    assert_eq!(page.peek().typed_to, "/", "the entry was dropped");
    assert!(page.peek().misread(List::To).is_some(), "To is not marked");
    assert!(page.peek().misread(List::Cc).is_none(), "Cc is marked");
    assert_eq!(page.peek().notice, None, "the page put up a notice");

    typed(
        page,
        List::To,
        "ada@example.test".to_owned(),
        crate::ui::fixtures::client(&store),
    )
    .await;
    assert!(
        page.peek().misread(List::To).is_none(),
        "typing left the mark"
    );
    page.write().typed_to = "ada@".to_owned();
    assert!(!commit_typed(&mut page.write(), List::To));
    assert!(!commit_typed(&mut page.write(), List::To));
    let count = page.peek().misread(List::To).map(|misread| misread.count);
    page.write().typed_to = "ada@example.test".to_owned();
    assert!(commit_typed(&mut page.write(), List::To));
    assert!(page.peek().misread.is_none(), "an address left the mark");
    assert_eq!(count, Some(2), "a second refusal is not a new one");
}

/// A comma after what is no address keeps it apart from what is typed next: the address after it
/// is taken alone, and what is left stays marked.
#[tokio::test]
async fn a_refused_entry_is_never_run_together_with_the_next() {
    use crate::compose::composer::recipients::typed;
    let (store, _dir) = seeded().await;
    let held = held(page_of(""));
    let page = held.page;
    let client = crate::ui::fixtures::client(&store);
    typed(page, List::To, "Smith,".to_owned(), client.clone()).await;
    let left = page.peek().typed_to.clone();
    assert_eq!(left, "Smith, ");
    assert!(page.peek().misread(List::To).is_some(), "To is not marked");
    // Deleting the comma deletes it.
    typed(page, List::To, "Smith,".to_owned(), client.clone()).await;
    assert_eq!(page.peek().typed_to, "Smith,");
    typed(page, List::To, format!("{left}jane@corp.test,"), client).await;
    let to: Vec<String> = page.peek().to.iter().map(|to| to.address.clone()).collect();
    assert_eq!(to, ["jane@corp.test"]);
    assert_eq!(page.peek().typed_to, "Smith, ");
}

/// What the page does not show is the draft's own, and an edit leaves it: who it is from, what it
/// answers and which draft it is.
#[test]
fn an_edit_changes_only_what_the_page_shows() {
    let base = Draft {
        to: vec![address("ada@example.test")],
        bcc: vec![address("blind@example.test")],
        in_reply_to: Some(mail_domain::MessageId::generate()),
        ..draft_of("")
    };
    let mut page = Page::of(&base, Vec::new(), Vec::new());
    page.subject = "Lunch, moved".to_owned();
    let saved = page.apply_to(&base, at(1));
    assert_eq!(saved.subject, "Lunch, moved");
    assert_eq!(saved.to, base.to);
    assert_eq!(saved.bcc, base.bcc, "the blind recipient was dropped");
    assert_eq!(saved.identity, base.identity);
    assert_eq!(saved.in_reply_to, base.in_reply_to, "threading was lost");
    assert_eq!(saved.id, base.id, "a second draft was made");
}

fn address(email: &str) -> mail_domain::Address {
    mail_domain::Address {
        name: None,
        email: email.parse().expect("an address"),
    }
}
