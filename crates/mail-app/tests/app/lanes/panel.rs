//! Lane 22: the ⌘K card's commands. A command is listed only while it applies: nothing that
//! acts on a conversation with none open. Run by its typed name, it acts on the conversation
//! that was open before the name narrowed the list. A list of templates or people with nothing
//! in it says so.

use mail_ui_model::copy;

use super::drive::{Drive, Key, PRIMARY};
use super::window::{INBOX, Window, panel_row, panel_settled};

/// The card's field.
const FIELD: &str = ".ds-search-card input";

/// ⌘K with `text` typed, its rows answering it.
fn typed(window: &mut Window, text: &str) {
    window.press(&[PRIMARY], Key::Char('k'), 1);
    window.until("⌘K puts the keyboard in the card", |h| {
        h.is_focused(FIELD)
    });
    window.type_text(text);
    window.until("the card answers what was typed", panel_settled);
}

/// Escape until the card is gone.
fn leave(window: &mut Window) {
    window.press(&[], Key::Escape, 2);
    window.until("the card goes", |h| h.count(".ds-search-card") == 0);
}

/// Pick the row that names `command`, once it is listed.
fn pick(window: &mut Window, command: &str) {
    let what = format!("the card offers {command}");
    window.until(&what, |h| {
        panel_settled(h) && panel_row(h, command).is_some()
    });
    let n = panel_row(&window.harness, command).unwrap_or_default();
    window.click(&format!(".ds-search-card-rows .ds-menu > :nth-child({n})"));
}

#[test]
fn a_command_is_offered_only_where_it_applies_and_acts_on_the_open_conversation() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        for command in [copy::menus::PRINT_CONVERSATION, copy::menus::APPLY_RULES] {
            typed(&mut window, command);
            assert_eq!(
                panel_row(&window.harness, command),
                None,
                "{command} is offered with no conversation open"
            );
            leave(&mut window);
        }

        // The typed name lists no mail; the command still has the conversation that was open.
        window.open_subject(INBOX[0].1);
        typed(&mut window, copy::menus::APPLY_RULES);
        pick(&mut window, copy::menus::APPLY_RULES);
        window.until("the rules ran over the open conversation", |h| {
            h.text_of(".ds-toast-body")
                .is_some_and(|said| said.contains(&copy::status::rules_applied(0)))
        });
    });
}

#[test]
fn empty_trash_asks_about_the_trash_while_the_list_shows_a_search() {
    crate::lane(async move {
        let mut window = Window::open(async |store| {
            let trashed = super::look::conversation(store, INBOX[1].1).await.id;
            mail_core::act::perform(
                store,
                mail_domain::On::Conversation(trashed),
                mail_domain::Op::Trash,
                mail_logic::erase::Delete::ToTrash,
                jiff::Timestamp::now(),
            )
            .await
            .expect("filed in Trash");
        })
        .await;
        typed(&mut window, "lunch");
        window.press(&[], Key::Enter, 1);
        window.until("the list shows the search", |h| {
            h.count(".ds-search-card") == 0 && h.count(".list .ds-thread") == 1
        });
        typed(&mut window, copy::menus::EMPTY_TRASH);
        pick(&mut window, copy::menus::EMPTY_TRASH);
        window.until("the alert asks", |h| h.count(".ds-alert") == 1);
    });
}

#[test]
fn a_list_with_nothing_in_it_says_so() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        typed(&mut window, copy::menus::NEW_FROM_TEMPLATE);
        pick(&mut window, copy::menus::NEW_FROM_TEMPLATE);
        window.until("it says there are no templates", |h| {
            h.text_of(".ds-search-card-rows")
                .is_some_and(|rows| rows.contains(copy::empty::NO_TEMPLATES))
        });
        leave(&mut window);

        typed(&mut window, copy::menus::NEW_MESSAGE_TO);
        pick(&mut window, copy::menus::NEW_MESSAGE_TO);
        window.until("the card lists people", |h| {
            h.is_focused(FIELD) && h.attr(FIELD, "value").as_deref() == Some("")
        });
        window.type_text("zzzz");
        window.until("it says nobody was found", |h| {
            h.text_of(".ds-search-card-rows")
                .is_some_and(|rows| rows.contains(copy::empty::NO_ONE_FOUND))
        });
    });
}

#[test]
fn the_card_closed_gives_the_keyboard_back_to_what_had_it() {
    crate::lane(async move {
        const LIST: &str = ".list .ds-virtual-list";
        let mut window = Window::open(async |_| {}).await;
        window.open_subject(INBOX[0].1);
        window.until("the list has the keyboard", |h| h.is_focused(LIST));
        window.press(&[PRIMARY], Key::Char('k'), 1);
        window.until("⌘K puts the keyboard in the card", |h| {
            h.is_focused(FIELD)
        });
        window.press(&[], Key::Escape, 1);
        window.until("Escape gives the list its keyboard back", |h| {
            h.count(".ds-search-card") == 0 && h.is_focused(LIST)
        });
    });
}

/// Return in the Export sheet is Export, and a path it cannot write stays in the field: once what
/// was wrong is put right, Return writes to the place typed.
#[test]
fn return_exports_and_a_failed_export_keeps_the_path_typed() {
    crate::lane(async move {
        const TO: &str = ".sheet-form [aria-label=\"Where to write it\"]";
        const ASKED_TO_EXPORT: &str = ".sheet-actions [data-answers=\"return\"]";
        let mut window = Window::open(async |_| {}).await;
        typed(&mut window, copy::menus::EXPORT_MAIL);
        pick(&mut window, copy::menus::EXPORT_MAIL);
        window.until("the messages are counted", |h| {
            h.is_focused(".sheet-form input")
                && h.count(ASKED_TO_EXPORT) == 1
                && h.attr(ASKED_TO_EXPORT, "aria-disabled").is_none()
        });
        let later = window.saves().join("later");
        let target = later.join("out.mbox");
        window.click(TO);
        window.press(&[PRIMARY], Key::Char('a'), 1);
        window.type_text(&target.display().to_string());
        window.press(&[], Key::Enter, 1);
        // What is said stands over the buttons, not among them, where its length would part them.
        window.until("the folder that is not there is said", |h| {
            h.count(".sheet-form > [role=\"alert\"]") == 1
        });
        let top = |selector: &str| window.harness.rect(selector).expect(selector).top().0;
        let cancel = top(".sheet-actions button:first-child");
        assert_eq!(
            cancel,
            top(ASKED_TO_EXPORT),
            "Cancel and Export are side by side"
        );
        std::fs::create_dir_all(&later).unwrap();
        window.press(&[], Key::Enter, 1);
        window.until("it is written where it was asked for", |_| target.exists());
    });
}
