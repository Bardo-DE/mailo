//! Lane 10: a rule. A message from Edsger arrives; Settings → Rules makes "from Edsger → Archive"
//! on New Rule…'s page, from its From row, with "Also apply" checked; saving files the message,
//! and the main window's inbox follows.

use mail_core::Store;
use mail_ui_model::copy;
use tokio::runtime::Handle;
use ui_harness::Harness;

use super::drive::{Drive, Key};
use super::hands::{click, scroll_to, type_text, until};
use super::look::inbox_at;
use super::window::{Window, hours_ago, row_of};

const ARRIVING: &str = "Agenda for Monday";

/// What carries `label` as its accessible name.
fn labelled(label: &str) -> String {
    format!("[aria-label=\"{label}\"]")
}

/// In Settings → Rules: a rule archiving whatever Edsger sends, made on the page New Rule…
/// pushes, applied to the mail already here, and kept by Save Rule, which goes back to the list.
fn make_the_rule(settings: &mut Harness, rt: &Handle, store: &Store) {
    // The From row's field, which a new rule opens on.
    let from = format!("input{}", labelled(copy::fields::FROM));
    let save = labelled(copy::aria::SAVE_RULE);
    let add = labelled(copy::aria::ADD_ACTION);
    let row = format!("#rules-pane-open-{}", super::window::account());
    until(settings, "the account is listed", |h| h.count(&row) == 1);
    click(settings, &row);
    let new = labelled(copy::controls::NEW_RULE);
    until(settings, "the account's rules open", |h| h.count(&new) == 1);
    click(settings, &new);
    until(settings, "the rule's page opens", |h| h.count(&from) == 1);
    click(settings, &format!("input{}", labelled(copy::fields::NAME)));
    type_text(settings, "Edsger");
    click(settings, &from);
    type_text(settings, "edsger@example.test");
    until(
        settings,
        "the condition reads, so Save Rule is offered",
        |h| {
            h.count(&format!("{save}[disabled]")) == 0
                && h.count(&format!("{save}[aria-disabled=true]")) == 0
        },
    );
    scroll_to(settings, ".settings-scroll", &add);
    click(settings, &add);
    super::hands::menu_item(settings, copy::menus::ARCHIVE);
    scroll_to(settings, ".settings-scroll", ".ds-toggle");
    click(settings, ".ds-toggle");
    until(settings, "Also apply is on", |h| {
        h.count(".ds-toggle[aria-checked=true]") == 1
    });
    scroll_to(settings, ".settings-scroll", &save);
    click(settings, &save);
    until(settings, "the list shows the rule", |h| {
        h.count(&from) == 0
            && h.text_of(".settings-page")
                .is_some_and(|page| page.contains("Edsger"))
    });
    // A run says nothing when it ends: what it did is in the mail, and its bar goes.
    until(settings, "the rule ran to its end", |h| {
        h.count(".meter") == 0
            && !rt
                .block_on(inbox_at(store, jiff::Timestamp::now()))
                .contains(&ARRIVING.to_owned())
    });
    // The fixture's account has no password to reach its server with, so the save's push to it
    // may be refused in a dialog; a run that failed would say so in one of its own.
    let said = settings.text_of(".ds-alert").unwrap_or_default();
    assert!(
        !said.contains(&copy::titles::did_not_run("Edsger")),
        "the run said it failed: {said:?}"
    );
}

#[test]
fn a_rule_made_in_settings_files_the_mail_it_matches() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;

        // A message from Edsger arrives, as a sync stores it, before there is a rule.
        window
            .arrives(
                "agenda1",
                &format!(
                    "From: Edsger Dijkstra <edsger@example.test>\r\nTo: Me <me@example.test>\r\n\
             Subject: {ARRIVING}\r\nDate: {}\r\nMessage-ID: <agenda1@example.test>\r\n\r\n\
             Items attached below.\r\n",
                    hours_ago(0)
                ),
            )
            .await;
        window.until("the message shows in the inbox", |h| {
            row_of(h, ARRIVING).is_some()
        });

        // The rule, applied to the mail already here: both of Edsger's conversations leave the inbox.
        let store = std::sync::Arc::clone(&window.store);
        let rt = Handle::current();
        window.in_settings(copy::titles::RULES, |settings| {
            make_the_rule(settings, &rt, &store)
        });
        window.until("the main window's inbox follows", |h| {
            row_of(h, ARRIVING).is_none() && row_of(h, "Notes from the review").is_none()
        });
        assert_eq!(
            window.subjects(),
            [
                "Flight to the conference",
                "The invoice for September",
                "Lunch on Thursday"
            ]
        );
    });
}

/// A rule's date is picked on wheels: the keyboard stays on the day while a scroll turns the
/// month, though the months it goes through are not of one length, and what is taken is what the
/// wheels stand on.
#[test]
fn a_rule_s_date_keeps_the_keyboard_on_its_day_while_the_month_turns() {
    crate::lane(async move {
        use ui_components::prelude::Px;
        let mut window = Window::open(async |_| {}).await;
        window.in_settings(copy::titles::RULES, |settings| {
            let row = format!("#rules-pane-open-{}", super::window::account());
            until(settings, "the account is listed", |h| h.count(&row) == 1);
            click(settings, &row);
            let new = labelled(copy::controls::NEW_RULE);
            until(settings, "its rules open", |h| h.count(&new) == 1);
            click(settings, &new);
            let field = labelled(copy::aria::CONDITION_FIELD);
            until(settings, "the rule's page opens", |h| h.count(&field) == 1);
            click(settings, &field);
            super::hands::menu_item(settings, copy::fields::RECEIVED_BEFORE);
            let ask = format!("[aria-label^=\"{},\"]", copy::fields::RECEIVED_BEFORE);
            until(settings, "the date is asked for", |h| h.count(&ask) == 1);
            click(settings, &ask);
            let wheel = |name: &str| format!("[data-picked] [aria-label={name}]");
            let (day, month) = (wheel(copy::aria::DAY), wheel(copy::aria::MONTH));
            until(settings, "the day has the keyboard", |h| h.is_focused(&day));
            for _ in 0..3 {
                let at = super::hands::centre(settings, &month);
                let before = settings.attr(&month, "aria-valuetext");
                settings.wheel(at, Px(0.0), Px(-28.0));
                until(settings, "the month turns", |h| {
                    h.attr(&month, "aria-valuetext") != before
                });
                until(settings, "the day keeps the keyboard", |h| {
                    h.is_focused(&day)
                });
                let stood = settings.attr(&day, "aria-valuetext");
                super::hands::press(settings, &[], Key::Down, 1);
                until(settings, "Down turns the day", |h| {
                    h.attr(&day, "aria-valuetext") != stood
                });
            }
            let picked = settings.attr("[data-picked]", "data-picked");
            let says = settings.attr(&day, "aria-valuetext");
            let of_month = picked
                .as_deref()
                .and_then(|at| at.get(8..10)?.parse::<u8>().ok());
            assert_eq!(of_month.map(|day| day.to_string()), says, "{picked:?}");
        });
    });
}

/// Block Sender, from the reader's ⋯: a rule that files the sender's mail in Spam, first in the
/// order, and the conversation in Spam now.
#[test]
fn block_sender_makes_a_rule_and_files_the_conversation_in_spam() {
    crate::lane(async move {
        use mail_domain::{Filter, MailboxRole, RuleAction, TextMatch};
        let mut window = Window::open(async |_| {}).await;
        let subject = super::window::INBOX[0].1;
        let sender = super::look::conversation(&window.store, subject)
            .await
            .from
            .unwrap()
            .email;
        window.open_subject(subject);
        window.click(&format!(
            ".reader-head [aria-label=\"{}\"]",
            copy::aria::MORE
        ));
        window.menu_item(&copy::menus::block_sender(&sender));
        window.until("the toast says the sender is blocked", |h| {
            h.text_of(".ds-toast-body") == Some(copy::toasts::blocked(&sender))
        });
        window
            .until_stored("the conversation is in Spam", async |client| {
                super::look::conversation(client.source(), subject)
                    .await
                    .mailboxes
                    .contains(MailboxRole::Spam)
            })
            .await;
        let rules = window
            .client
            .stored()
            .rules(super::window::account())
            .await
            .unwrap();
        let block = rules
            .iter()
            .find(|rule| rule.filter == Filter::From(TextMatch::Exact(sender.to_string())))
            .expect("a rule for the sender");
        assert_eq!(block.actions, vec![RuleAction::Spam]);
        assert!(rules.iter().all(|rule| rule.position >= block.position));

        // The one toast's Undo takes back both: the rule and the move to Spam. The toast came up
        // under a still pointer, which it ignores until the pointer moves, so it moves, as a
        // person's does on the way to the button.
        let body = window
            .harness
            .centre(".ds-toast-body")
            .expect("the toast is drawn");
        window.harness.pointer_move(body);
        window.click(".ds-toast-action");
        window
            .until_stored("the conversation is out of Spam", async |client| {
                !super::look::conversation(client.source(), subject)
                    .await
                    .mailboxes
                    .contains(MailboxRole::Spam)
            })
            .await;
        let rules = window
            .client
            .stored()
            .rules(super::window::account())
            .await
            .unwrap();
        assert!(
            rules
                .iter()
                .all(|rule| rule.filter != Filter::From(TextMatch::Exact(sender.to_string()))),
            "the rule is still there: {rules:?}"
        );
    });
}
