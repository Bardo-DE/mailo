//! A conversation row's menu, driven the way a person does: a right click on the row, then the
//! item that says what to do. A row has no action buttons of its own; its one button is the ⋯,
//! and every action is in this menu.
//!
//! Included by the integration tests through `#[path]`, beside `settle.rs` and `drive.rs`.

use super::drive::Drive;
use super::settle::settle_until;
use ui_components::base::press::PointerButton;
use ui_harness::Harness;

/// The open menu's children, items and rules alike, by position (1-based).
fn child(n: usize) -> String {
    format!(".ds-menu-list > :nth-child({n})")
}

/// Right-click the row `row` (a selector for its list item) on its subject line, and wait for
/// its menu to open.
pub fn open_row_menu(harness: &mut Harness, row: &str) {
    let line = format!("{row} .ds-thread-sub");
    let at = harness
        .centre(&line)
        .unwrap_or_else(|| panic!("{line} is not drawn:\n{}", harness.html()));
    harness.press(at, PointerButton::Secondary);
    settle_until(harness, |h| h.count(".ds-menu .ds-menu-item") > 0);
}

/// The open menu's item names, in order.
pub fn menu_names(harness: &Harness) -> Vec<String> {
    (1..=harness.count(".ds-menu-list > *"))
        .filter_map(|n| harness.text_of(&format!("{} .ds-menu-label", child(n))))
        .collect()
}

/// What a menu row is called: its label, less the character that leads one whose tile is one.
pub fn item_name(label: &str) -> &str {
    label
        .rsplit_once('\u{2003}')
        .map_or(label, |(_, name)| name)
        .trim()
}

/// Click the menu's item named `name` once it is up and stands where it is drawn, and say which
/// row of the menu it was. What happens next is the caller's to wait for: a pick that opens a further
/// menu or a sheet leaves the item's row standing.
pub fn click_menu_item(harness: &mut Harness, name: &str) -> String {
    settle_until(harness, |h| {
        menu_names(h).iter().any(|label| item_name(label) == name)
    });
    let n = (1..=harness.count(".ds-menu-list > *"))
        .find(|n| {
            harness
                .text_of(&format!("{} .ds-menu-label", child(*n)))
                .is_some_and(|label| item_name(&label) == name)
        })
        .unwrap_or_else(|| {
            panic!(
                "no menu item is named {name:?}: {:?}\n{}",
                menu_names(harness),
                harness.html()
            )
        });
    let item = child(n);
    settle_until(harness, |h| {
        h.centre(&item).is_some_and(|at| h.hits(at, &item))
    });
    let at = harness.centre(&item).unwrap_or_default();
    harness.click(at);
    item
}

/// Press the open menu's item named `name` once it stands where it is drawn, and wait for the
/// menu to go: the UI kit blinks the item, then acts. A pick that opens a further menu (Snooze…,
/// Label…, Move to…) leaves that one up.
pub fn press_menu_item(harness: &mut Harness, name: &str) {
    let item = click_menu_item(harness, name);
    let label = format!("{item} .ds-menu-label");
    settle_until(harness, |h| {
        !h.text_of(&label).is_some_and(|text| text.trim() == name)
    });
}

/// Right-click the row `row` and pick `name` from its menu.
pub fn row_action(harness: &mut Harness, row: &str, name: &str) {
    open_row_menu(harness, row);
    press_menu_item(harness, name);
}
