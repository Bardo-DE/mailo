//! Lane 22: the editor pages of Settings, by key. A new page has the keyboard in its first
//! field, Escape leaves a field before it leaves a page, a page with a Save button asks before
//! its changes are lost, and a list with nothing in it says so.

use mail_ui_model::copy;
use ui_harness::Harness;

use super::drive::{Drive, Key};
use super::hands::{click, ms, scroll_to, type_text, until};
use super::window::{Window, account};

/// What carries `label` as its accessible name.
fn labelled(label: &str) -> String {
    format!("[*|aria-label=\"{label}\"]")
}

/// The one-line field named `label`.
fn field(label: &str) -> String {
    format!("input{}", labelled(label))
}

/// The alert's button that gives the changes up.
const DISCARD: &str = ".ds-alert [*|data-role=\"destructive\"]";

fn asks(h: &Harness) -> bool {
    h.count(".ds-alert") == 1
}

fn value(h: &Harness, field: &str) -> Option<String> {
    h.attr(field, "value")
}

/// New Rule opens in its name; Escape leaves the name, then asks before the rule is dropped, as
/// the sidebar does; Keep Editing keeps what was typed and Discard Changes lets it go.
fn drop_a_new_rule(settings: &mut Harness) {
    let row = format!("#rules-pane-open-{}", account());
    until(settings, "the account is listed", |h| h.count(&row) == 1);
    click(settings, &row);
    let new = labelled(copy::controls::NEW_RULE);
    until(settings, "the account's rules open", |h| h.count(&new) == 1);
    click(settings, &new);
    let name = field(copy::fields::NAME);
    until(settings, "a new rule's name has the keyboard", |h| {
        h.is_focused(&name)
    });
    type_text(settings, "Half");
    settings.key(Key::Escape);
    until(settings, "Escape leaves the field", |h| {
        !h.is_focused(&name)
    });
    assert_eq!(value(settings, &name).as_deref(), Some("Half"));
    assert!(!asks(settings), "leaving a field asked");

    settings.key(Key::Escape);
    until(settings, "leaving the page asks", asks);
    settings.advance(ms(400));
    settings.key(Key::Escape);
    until(settings, "Keep Editing answers it", |h| !asks(h));
    assert_eq!(value(settings, &name).as_deref(), Some("Half"));

    click(
        settings,
        &format!(".ds-sidebar {}", labelled(copy::titles::GENERAL)),
    );
    until(settings, "the sidebar asks too", asks);
    settings.advance(ms(400));
    click(settings, DISCARD);
    until(settings, "Discard Changes goes where it was asked", |h| {
        h.count(&format!(
            ".settings-page[*|data-page=\"{}\"]",
            copy::titles::GENERAL
        )) == 1
    });
}

#[test]
fn a_new_rule_opens_in_its_name_and_asks_before_it_is_dropped() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.in_settings(copy::titles::RULES, drop_a_new_rule);
    });
}

/// New Space opens with its name selected, so what is typed, spaces and all, is the name. Add
/// Alias… opens its fields with the keyboard in the first, and Escape twice asks rather than
/// leaving the account with something typed.
#[test]
fn new_pages_and_new_fields_take_the_keyboard() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.in_settings(copy::titles::SPACES, |settings| {
            click(settings, "#spaces-pane-new");
            let name = field(copy::fields::SPACE_NAME);
            until(settings, "a new Space's name has the keyboard", |h| {
                h.is_focused(&name)
            });
            type_text(settings, "Work stuff");
            assert_eq!(value(settings, &name).as_deref(), Some("Work stuff"));
        });
        window.in_settings(copy::titles::ACCOUNTS, |settings| {
            let row = format!("#accounts-pane-open-{}", account());
            until(settings, "the account is listed", |h| h.count(&row) == 1);
            click(settings, &row);
            let add = "#account-add-alias";
            until(settings, "the account's page offers an alias", |h| {
                h.count(add) == 1
            });
            scroll_to(settings, ".settings-scroll", add);
            click(settings, add);
            let name = field(copy::fields::NAME);
            until(settings, "the alias's name has the keyboard", |h| {
                h.is_focused(&name)
            });
            type_text(settings, "Second");
            settings.key(Key::Escape);
            until(settings, "Escape leaves the field", |h| {
                !h.is_focused(&name)
            });
            settings.key(Key::Escape);
            until(settings, "leaving the account asks", asks);
        });
    });
}

#[test]
fn a_search_that_finds_nobody_says_so() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.in_settings(copy::titles::CONTACTS, |settings| {
            click(settings, &field(copy::fields::SEARCH_CONTACTS));
            type_text(settings, "qqqq");
            until(settings, "the list says there are no results", |h| {
                h.text_of(".settings-page")
                    .is_some_and(|page| page.contains(copy::empty::NO_RESULTS))
            });
        });
    });
}
