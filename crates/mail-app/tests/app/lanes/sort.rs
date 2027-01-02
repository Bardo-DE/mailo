//! Lane 15: sorting the list. The Filter menu's Sort By sorts the inbox by subject, then the other
//! way, and the order is kept in `settings.toml` under the inbox's id; a window opened over a
//! kept order lists the inbox in it from its first rows.

use mail_domain::{Property, Sort, SortDir};
use mail_ui_model::copy;
use mail_ui_model::settings::ListOrder;
use ui_harness::Harness;

use super::look::row;
use super::seed::INBOX;
use super::window::Window;

/// The inbox's id in `window.sorts`.
const INBOX_ID: mail_logic::place_id::PlaceId = mail_logic::place_id::PlaceId::INBOX;

fn filter() -> String {
    format!(".list-head button[aria-label=\"{}\"]", copy::aria::FILTER)
}

/// The subjects of the list's rows, top to bottom.
fn subjects(harness: &Harness) -> Vec<String> {
    (1..=harness.count(".list .ds-list-item"))
        .filter_map(|n| harness.text_of(&format!("{} .ds-thread-sub", row(n))))
        .map(|subject| subject.trim().to_owned())
        .filter(|subject| !subject.is_empty())
        .collect()
}

/// The seeded inbox's subjects, A to Z.
fn a_to_z() -> Vec<String> {
    let mut subjects: Vec<String> = INBOX.iter().map(|(_, s)| (*s).to_owned()).collect();
    subjects.sort_by_key(|s| s.to_lowercase());
    subjects
}

/// Pick `name` under the Filter menu's Sort By.
fn sort_by(window: &mut Window, name: &str) {
    window.click(&filter());
    window.until("the menu opens", |h| h.count(".ds-menu") >= 1);
    window.submenu_item(copy::menus::SORT_BY, name);
    window.until("the menu closes", |h| h.count(".ds-menu") == 0);
}

#[test]
fn the_list_sorts_from_its_filter_menu_and_keeps_the_order() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let newest: Vec<String> = INBOX.iter().map(|(_, s)| (*s).to_owned()).collect();
        window.until("the inbox is newest first", |h| subjects(h) == newest);

        sort_by(&mut window, copy::menus::sort_key(Property::Subject));
        let want = a_to_z();
        window.until("the inbox is A to Z", |h| subjects(h) == want);

        let [_, z_to_a] = copy::menus::sort_dirs(Property::Subject);
        sort_by(&mut window, z_to_a);
        let want: Vec<String> = a_to_z().into_iter().rev().collect();
        window.until("the inbox is Z to A", |h| subjects(h) == want);

        // The order is written a moment after the choice, off the drawing thread.
        let root = mail_ui_model::settings::SettingsFile::in_dir(&window.dirs().config);
        let want = Some(ListOrder(Sort {
            property: Property::Subject,
            dir: SortDir::Desc,
        }));
        window.until("the order is kept under the inbox's id", move |_| {
            mail_ui_model::settings::load(&root)
                .window
                .sorts
                .get(&INBOX_ID)
                == want.as_ref()
        });

        // Back to the date.
        let [_, newest_first] = copy::menus::sort_dirs(Property::Date);
        sort_by(&mut window, newest_first);
        window.until("the inbox is newest first again", |h| subjects(h) == newest);
    });
}

#[test]
fn a_kept_order_is_the_list_s_when_the_window_opens() {
    crate::lane(async move {
        let kept = Sort {
            property: Property::Subject,
            dir: SortDir::Asc,
        };
        let mut window = Window::open_with(
            jiff::Timestamp::now(),
            async |_| {},
            |dir, contexts| {
                let root = mail_ui_model::settings::SettingsFile::in_dir(&dir.join("config"));
                mail_ui_model::settings::change(&root, |settings| {
                    settings.window.sorts.insert(INBOX_ID, ListOrder(kept));
                })
                .expect("settings.toml is written");
                contexts
            },
        )
        .await;
        let want = a_to_z();
        window.until("the inbox opens A to Z", |h| subjects(h) == want);
    });
}
