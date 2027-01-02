//! Lane 16: the message list's own keys and ends, and what stays listed while it is read. The
//! arrows move as j and k do, and pick with Shift; Home, End and Select All mean the whole list,
//! however much of it is read; j goes on from a row that has left; under the Unread filter the
//! open row stays until another is opened; and a label made from a row's menu is made.

use mail_core::Store;
use mail_core::client::Perform;
use mail_domain::{On, Op};
use mail_ui_model::copy;
use ui_blitz::Extent;
use ui_components::base::geometry::units::Px;
use ui_components::prelude::Point;
use ui_harness::Input;

use super::drive::{Drive, Key, PRIMARY};
use super::hands::ms;
use super::look::conversation;
use super::row_menu::{open_row_menu, press_menu_item};
use super::seed::deliver;
use super::triage::{item, picked, reading};
use super::window::{INBOX, Window, account, hours_ago, row_of};

/// How many older conversations [`older`] adds: more than a page of the list.
const OLDER: usize = 120;

/// How many snapshots the store has open at once, at most (`mail-store`'s `connect.rs`).
pub const STORE_READERS: usize = 4;

/// `Report 001` to `Report 120` under the seeded inbox, newest first.
async fn older(store: &Store) {
    for n in 1..=OLDER {
        let date = hours_ago(100 + i64::try_from(n).expect("a small number"));
        let raw = format!(
            "From: Reports <reports@example.test>\r\nTo: me@example.test\r\n\
             Subject: Report {n:03}\r\nMessage-ID: <report-{n}@example.test>\r\n\
             Date: {date}\r\n\r\nFigures.\r\n"
        );
        deliver(store, &format!("report-{n}"), &raw).await;
    }
}

/// Whether the list's header counts `count` picked rows.
fn counts(harness: &ui_harness::Harness, count: usize) -> bool {
    harness
        .text_of(".list-col")
        .is_some_and(|text| text.contains(&copy::status::selected(count)))
}

#[test]
fn an_arrow_moves_one_row_and_with_shift_picks_as_shift_j_does() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let [first, second, third, _] = INBOX.map(|(_, subject)| subject);
        window.open_subject(first);

        window.press(&[], Key::Down, 1);
        window.until("Down opens the second", |h| reading(h, second));
        window.press(&[], Key::Down, 1);
        window.until("Down opens the third", |h| reading(h, third));
        window.press(&[], Key::Up, 1);
        window.until("Up opens the second", |h| reading(h, second));

        window.press(&[Key::Shift], Key::Down, 2);
        window.until("three rows are picked", |h| counts(h, 3));
        assert_eq!(picked(&window), [2, 3, 4]);
    });
}

#[test]
fn end_opens_the_last_of_the_whole_list_and_home_the_first() {
    crate::lane(async move {
        let mut window = Window::open(older).await;
        let first = INBOX[0].1;
        window.open_subject(first);

        window.press(&[], Key::End, 1);
        window.until("End opens the oldest", |h| reading(h, "Report 120"));
        window.press(&[], Key::Home, 1);
        window.until("Home opens the newest", |h| reading(h, first));
    });
}

#[test]
fn select_all_picks_the_whole_list_and_not_only_the_page_read() {
    crate::lane(async move {
        let mut window = Window::open(older).await;
        window.open_subject(INBOX[0].1);

        window.press(&[PRIMARY], Key::Char('a'), 1);
        window.until("every conversation is picked", |h| {
            counts(h, INBOX.len() + OLDER)
        });
    });
}

#[test]
fn a_list_sorted_anew_starts_at_its_top() {
    crate::lane(async move {
        let mut window = Window::open(older).await;
        let at = window.centre(".list");
        for _ in 0..20 {
            window.harness.wheel(
                at,
                ui_components::prelude::Px(0.0),
                ui_components::prelude::Px(-400.0),
            );
            window.harness.advance(ms(20));
        }
        window.until("the list has scrolled from its top", |h| {
            h.count(&item(1)) == 0
        });

        let filter = format!(".list-head button[aria-label=\"{}\"]", copy::aria::FILTER);
        window.click(&filter);
        window.until("the menu opens", |h| h.count(".ds-menu") >= 1);
        window.submenu_item(
            copy::menus::SORT_BY,
            copy::menus::sort_key(mail_domain::Property::Subject),
        );
        window.until("the new order is drawn from its first row", |h| {
            h.count(&item(1)) == 1
        });
    });
}

#[test]
fn j_goes_on_from_a_conversation_that_was_archived() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let [_, second, third, _] = INBOX.map(|(_, subject)| subject);
        window.open_subject(second);

        window.press(&[], Key::Char('e'), 1);
        window.until("the second leaves", |h| row_of(h, second).is_none());
        window.press(&[], Key::Char('j'), 1);
        window.until("j opens the one that was after it", |h| reading(h, third));
    });
}

#[test]
fn archiving_what_is_read_keeps_it_opens_the_next_or_shows_the_list() {
    crate::lane(async move {
        use mail_ui_model::settings::AfterFiling;
        for then in [
            AfterFiling::KeepOpen,
            AfterFiling::OpenNext,
            AfterFiling::ShowList,
        ] {
            let mut window = Window::open_with(
                jiff::Timestamp::now(),
                async |_: &Store| {},
                move |dir, contexts| {
                    let file = mail_ui_model::settings::SettingsFile::in_dir(&dir.join("config"));
                    mail_ui_model::settings::change(&file, |settings| {
                        settings.reading.after_filing = then;
                    })
                    .expect("the settings are written");
                    contexts
                },
            )
            .await;
            let [_, second, third, _] = INBOX.map(|(_, subject)| subject);
            window.open_subject(second);

            window.press(&[], Key::Char('e'), 1);
            window.until("the second leaves", |h| row_of(h, second).is_none());
            match then {
                AfterFiling::KeepOpen => {
                    window.until("it is archived", |h| h.count(".ds-toast") == 1);
                    assert!(reading(&window.harness, second), "still open");
                }
                AfterFiling::OpenNext => {
                    window.until("the next is opened", |h| reading(h, third));
                }
                AfterFiling::ShowList => {
                    window.until("the reader closes", |h| {
                        !reading(h, second) && !reading(h, third)
                    });
                }
            }
            if then == AfterFiling::ShowList {
                window.press(&[], Key::Enter, 1);
                window.until("Return opens the one after it", |h| reading(h, third));
            }
        }
    });
}

#[test]
fn under_the_unread_filter_the_open_row_stays_until_another_is_opened() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let [first, second, third, _] = INBOX.map(|(_, subject)| subject);
        // Read before the filter is on, so that it leaving says the list is narrowed.
        window.open_subject(first);
        let first_row = format!("{} .ds-row", item(1));
        window.until("the first is read", |h| {
            h.attr(&first_row, "data-emphasis").as_deref() == Some("plain")
        });
        window.press(&[PRIMARY, Key::Alt], Key::Char('u'), 1);
        window.until("the filter keeps the unread", |h| {
            row_of(h, first).is_none()
        });
        window.open_subject(second);

        // Read, and still listed where it was.
        let row = format!("{} .ds-row", item(1));
        window.until("its row stays, read", |h| {
            h.attr(&row, "data-emphasis").as_deref() == Some("plain")
                && row_of(h, second) == Some(1)
        });

        // Gone back from in a narrow window, it is still the row the keyboard is on.
        window.harness.resize_window(Extent::new(480, 800));
        window.click(".back-bar button");
        window.until("the list again", |h| {
            h.count(".back-bar") == 0 && h.is_focused(".list .ds-virtual-list")
        });
        window.harness.advance(ms(600));
        assert_eq!(row_of(&window.harness, second), Some(1));
        assert_eq!(picked(&window), [1]);
        window.harness.resize_window(Extent::new(1200, 800));

        window.press(&[], Key::Char('j'), 1);
        window.until("j opens the next unread", |h| reading(h, third));
        window.until("the one left behind goes", |h| row_of(h, second).is_none());
    });
}

#[test]
fn the_open_row_held_under_the_unread_filter_goes_once_it_is_archived_elsewhere() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let [first, second, third, ..] = INBOX.map(|(_, subject)| subject);
        window.open_subject(first);
        let first_row = format!("{} .ds-row", item(1));
        window.until("the first is read", |h| {
            h.attr(&first_row, "data-emphasis").as_deref() == Some("plain")
        });
        window.press(&[PRIMARY, Key::Alt], Key::Char('u'), 1);
        window.until("the filter keeps the unread", |h| {
            row_of(h, first).is_none()
        });
        window.open_subject(second);
        window.until("it is read and stays", |h| {
            reading(h, second) && row_of(h, second).is_some()
        });

        // Not by the window: as another device's sync would have it.
        let thread = conversation(&window.store, second).await.id;
        window
            .client
            .act(Perform {
                ops: vec![(On::Conversation(thread), Op::Archive)],
                delete: mail_logic::erase::Delete::ToTrash,
            })
            .await
            .expect("the archive is made");

        window.until("its row goes, the others stay", |h| {
            row_of(h, second).is_none() && row_of(h, third).is_some()
        });
    });
}

#[test]
fn select_all_while_an_archive_is_written_still_takes_the_whole_list() {
    crate::lane(async move {
        let mut window = Window::open(older).await;
        window.open_subject(INBOX[0].1);

        // No time passes between the two, so the row is gone from the list and the write not yet
        // answered.
        window.harness.chord(&[], Key::Char('e'));
        window.harness.chord(&[PRIMARY], Key::Char('a'));
        window.until("every conversation left is picked", |h| {
            counts(h, INBOX.len() + OLDER - 1)
        });
    });
}

#[test]
fn a_key_after_select_all_drops_it_while_it_waits_for_the_list() {
    crate::lane(async move {
        let mut window = Window::open(older).await;
        window.open_subject(INBOX[0].1);

        // Every connection the store reads on, taken: what the window asks now waits for them.
        let mut readers = Vec::new();
        for _ in 0..STORE_READERS {
            readers.push(window.store.read().await.expect("a reader"));
        }
        window.press(&[PRIMARY], Key::Char('a'), 1);
        // A key that does nothing of its own here.
        window.press(&[], Key::Char('q'), 1);
        drop(readers);

        window.until("the whole list is read", |h| {
            h.attr(&item(1), "aria-setsize")
                .and_then(|rows| rows.parse::<usize>().ok())
                .is_some_and(|rows| rows >= INBOX.len() + OLDER)
        });
        assert_eq!(picked(&window), [1], "only the open row is selected");
    });
}

#[test]
fn page_down_and_page_up_move_a_screenful() {
    crate::lane(async move {
        let mut window = Window::open(older).await;
        let first = INBOX[0].1;
        window.open_subject(first);

        window.press(&[], Key::PageDown, 1);
        window.until("Page Down opens one further down", |h| {
            !reading(h, first) && !reading(h, INBOX[1].1)
        });
        window.press(&[], Key::PageUp, 1);
        window.until("Page Up comes back", |h| reading(h, first));
    });
}

#[test]
fn a_dragged_row_let_go_clicks_nothing() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let [_, second, third, _] = INBOX.map(|(_, subject)| subject);
        window.until("the rows are drawn", |h| row_of(h, third).is_some());
        let from = window.centre(&item(2));
        // Onto another row, which takes no drop.
        let to = window.centre(&item(3));
        drag(&mut window, from, to);
        assert!(!reading(&window.harness, third), "the release opened a row");
        assert!(
            !reading(&window.harness, second),
            "the release opened the row dragged"
        );

        // Onto a place that takes it: filed, and the window stays where it is.
        let archive = window.centre(".side [data-place=\"Archive\"]");
        drag(&mut window, from, archive);
        window.until("the row is filed away", |h| row_of(h, second).is_none());
        assert!(
            row_of(&window.harness, third).is_some(),
            "the release turned the window to Archive"
        );
    });
}

/// Press at `from`, take the row in hand, and let go at `to`.
fn drag(window: &mut Window, from: Point, to: Point) {
    window.harness.send(Input::pointer_move(from));
    window.harness.send(Input::pointer_down(from));
    window.harness.send(Input::pointer_move(Point {
        x: Px(from.x.0 + 12.0),
        y: from.y,
    }));
    window.until("the row is in hand", |h| h.count(".ds-drag-ghost") == 1);
    window.harness.send(Input::pointer_move(to));
    window.harness.advance(ms(50));
    window.harness.send(Input::pointer_up(to));
    window.harness.advance(ms(300));
}

#[test]
fn a_label_made_from_a_row_s_menu_is_made_and_put_on_it() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let subject = INBOX[0].1;
        open_row_menu(&mut window.harness, &item(1));
        press_menu_item(&mut window.harness, copy::menus::LABEL);
        window.until("the labels are offered", |h| h.count(".ds-pick-list") == 1);
        window.type_text("Receipts\n");

        window
            .until_stored("the label is on the conversation", async |client| {
                let labels = client.stored().labels(account()).await.expect("the labels");
                let Some(made) = labels.iter().find(|label| label.name == "Receipts") else {
                    return false;
                };
                conversation(client.source(), subject)
                    .await
                    .labels
                    .contains(&made.id)
            })
            .await;
    });
}

#[test]
fn drafts_keeps_the_filter_button_and_disables_it() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let filter = format!(".list-head [aria-label=\"{}\"]", copy::aria::FILTER);
        window.click("[data-place=\"Drafts\"]");
        window.until("the button is there, and disabled", |h| {
            h.attr(&filter, "aria-disabled").as_deref() == Some("true")
        });
    });
}
