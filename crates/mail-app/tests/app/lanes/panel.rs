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
