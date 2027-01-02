//! Lane 16: the Filter menu. What is picked in it is an operator written into the search and shown
//! as a chip in the header; Unread (⌥⌘U) and Has Attachments narrow the Inbox together, and so do
//! dates; Clear Filters takes the operators out and leaves the rest of the line; a filter that
//! leaves nothing says so and clears from the empty list; the line stays across places; a search
//! is sorted and held to a mailbox from the same menu; and Search… on a place opens the panel on
//! it.

use mail_core::Store;
use mail_domain::{Change, ChangeId, Patch, ReadState};
use mail_ui_model::copy;

use super::drive::{Drive, Key, PRIMARY};
use super::look::conversation;
use super::window::{INBOX, Window, account, deliver, hours_ago, ms};
use ui_harness::Harness;

/// The newest conversation, unread, carrying a file.
const CONTRACT: &str = "The signed contract";
/// The oldest, read, carrying a file.
const RECEIPTS: &str = "Last year's receipts";

/// The toolbar's Filter button.
fn filter_button() -> String {
    format!(".list-head [aria-label=\"{}\"]", copy::aria::FILTER)
}

/// Pick `name` in the Filter menu.
fn pick(window: &mut Window, name: &str) {
    window.click(&filter_button());
    window.until("the menu opens", |h| h.count(".ds-menu") == 1);
    window.menu_item(name);
    window.until("the menu closes", |h| h.count(".ds-menu") == 0);
}

/// Pick `name` under the Filter menu's `parent`.
fn pick_under(window: &mut Window, parent: &str, name: &str) {
    window.click(&filter_button());
    window.until("the menu opens", |h| h.count(".ds-menu") == 1);
    window.submenu_item(parent, name);
    window.until("the menu closes", |h| h.count(".ds-menu") == 0);
}

/// The operators the header's search shows as chips, in order; empty while no search is.
fn chips(h: &Harness) -> Vec<String> {
    (1..=h.count(".list-head .search-face .ds-chip"))
        .filter_map(|n| {
            h.text_of(&format!(".list-head .search-face .ds-chip:nth-child({n})"))
                .map(|text| text.trim().to_owned())
        })
        .collect()
}

/// A message from Bob called `subject`, carrying a PDF, `hours` old.
async fn with_file(store: &Store, uidl: &str, subject: &str, hours: i64) {
    let raw = format!(
        "From: Bob <bob@example.test>\r\nTo: Me <me@example.test>\r\nSubject: {subject}\r\n\
         Date: {}\r\nMessage-ID: <{uidl}@example.test>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
         --mix\r\nContent-Type: text/plain; charset=UTF-8\r\n\r\nAttached.\r\n\
         --mix\r\nContent-Type: application/pdf; name=\"{uidl}.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"{uidl}.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQK\r\n--mix--\r\n",
        hours_ago(hours)
    );
    deliver(store, uidl, &raw).await;
}

/// Every message of the conversation called `subject` marked read, as a sync from another
/// device would have it.
async fn read(store: &Store, subject: &str) {
    let thread = conversation(store, subject).await.id;
    let messages =
        mail_core::fixtures::in_read!(store, |read| mail_core::read::thread(&mut read, thread)
            .await
            .expect("the conversation reads")
            .expect("the conversation")
            .messages);
    let changes = messages
        .into_iter()
        .map(|message| Change::MessageRead(message, ReadState::Read))
        .collect();
    mail_core::fixtures::in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes,
        },
        jiff::Timestamp::now(),
    )
    .await
    .expect("read"));
}

/// The seeded Inbox, two conversations of it read, and two that carry a file: one unread and
/// newest, one read and oldest.
async fn seeded(store: &Store) {
    with_file(store, "contract", CONTRACT, 0).await;
    with_file(store, "receipts", RECEIPTS, 9).await;
    read(store, INBOX[1].1).await;
    read(store, INBOX[3].1).await;
    read(store, RECEIPTS).await;
}

/// Wait until the list's rows are `want`, top to bottom.
fn until_rows(window: &mut Window, what: &str, want: &[&str]) {
    let want: Vec<String> = want.iter().map(|s| (*s).to_owned()).collect();
    window.until(what, |h| {
        let rows: Vec<String> = (1..=h.count(".list .ds-list-item"))
            .filter_map(|n| {
                let item = format!(".list .ds-list-item[aria-posinset=\"{n}\"]");
                if h.attr(&item, "data-exit").is_some() {
                    return None;
                }
                h.text_of(&format!("{item} .ds-thread-sub"))
                    .map(|text| text.trim().to_owned())
            })
            .collect();
        rows == want
    });
}

#[test]
fn the_filter_menu_narrows_the_list_through_the_search_and_clears() {
    crate::lane(async move {
        let mut window = Window::open(seeded).await;
        let every = [
            CONTRACT, INBOX[0].1, INBOX[1].1, INBOX[2].1, INBOX[3].1, RECEIPTS,
        ];
        until_rows(&mut window, "the Inbox lists all six", &every);
        let pressed = |window: &Window| {
            window
                .harness
                .attr(&filter_button(), "aria-pressed")
                .unwrap_or_default()
        };
        assert_eq!(pressed(&window), "false");

        pick(&mut window, copy::controls::FILTER_UNREAD);
        let unread = [CONTRACT, INBOX[0].1, INBOX[2].1];
        until_rows(&mut window, "Unread keeps the unread", &unread);
        assert_eq!(
            pressed(&window),
            "true",
            "the Filter button does not say the list is narrowed"
        );

        // What was picked is an operator of the search, and the header shows it as a chip.
        window.until("the header shows is:unread", |h| chips(h) == ["is:unread"]);
        assert_eq!(
            window
                .harness
                .count(".list-head .search-face .search-words"),
            0
        );
        assert_eq!(
            window
                .harness
                .text_of(".list-head .search-face .search-scope")
                .as_deref()
                .map(str::trim),
            Some("Inbox"),
            "the list left the Inbox for all mail"
        );

        // Picked again, the header and the list are the Inbox's again.
        pick(&mut window, copy::controls::FILTER_UNREAD);
        until_rows(&mut window, "Unread off restores every row", &every);
        window.until("the chip goes", |h| chips(h).is_empty());
        assert_eq!(window.harness.count(".list-head .search-face"), 0);
        pick(&mut window, copy::controls::FILTER_UNREAD);
        until_rows(&mut window, "Unread on again", &unread);

        // Has Attachments and a span of dates as well: all hold, and it is still the Inbox.
        pick(&mut window, copy::controls::FILTER_ATTACHMENTS);
        until_rows(&mut window, "Unread and Has Attachments", &[CONTRACT]);
        pick_under(&mut window, copy::menus::DATE, copy::menus::DATE_WEEK);
        window.until("all three chips", |h| {
            chips(h) == ["is:unread", "has:attachment", "newer:7d"]
        });
        until_rows(&mut window, "the contract is this week's", &[CONTRACT]);

        // Clear Filters: every row back.
        pick(&mut window, copy::controls::CLEAR_FILTERS);
        until_rows(&mut window, "Clear Filters brings every row back", &every);
        window.until("Clear Filters takes the chips out of the header", |h| {
            chips(h).is_empty()
        });

        // Starred leaves nothing: the list says so, and clears from there.
        pick(&mut window, copy::controls::FILTER_STARRED);
        window.until("the empty list says the filter left nothing", |h| {
            h.text_of(".ds-empty-state-title")
                .is_some_and(|title| title.contains(copy::empty::NOTHING_MATCHES_FILTER))
        });
        window.click(".ds-empty-state-action .ds-button");
        until_rows(&mut window, "the empty list's Clear Filters", &every);

        // ⌥⌘U is Unread, from the keyboard.
        window.press(&[PRIMARY, Key::Alt], Key::Char('u'), 1);
        until_rows(&mut window, "⌥⌘U keeps the unread", &unread);

        // Another place and back: the filter is in the search line, which stays, so it narrows
        // Sent as it narrowed the Inbox.
        window.click("[data-place=\"Sent\"]");
        window.until("Sent keeps the chip", |h| chips(h) == ["is:unread"]);
        window.click("[data-place=\"Inbox\"]");
        until_rows(&mut window, "the Inbox is still narrowed", &unread);
    });
}

/// Search for `line` from the panel and put the panel away, `found` matching.
fn search(window: &mut Window, line: &str, found: usize) {
    window.press(&[PRIMARY], Key::Char('k'), 1);
    window.until("⌘K puts the keyboard in the panel", |h| {
        h.is_focused(".ds-search-card input")
    });
    window.type_text(line);
    window.harness.advance(ms(800));
    window.press(&[], Key::Enter, 1);
    window.until("the matches are listed", |h| {
        h.count(".ds-search-card") == 0 && h.count(".list .ds-thread") == found
    });
}

/// A search with words keeps them when filters come and go: Unread is added after them, all mail
/// is searched, and Clear Filters takes the operators out and leaves the words.
#[test]
fn clear_filters_leaves_the_rest_of_the_search() {
    crate::lane(async move {
        let mut window = Window::open(seeded).await;
        search(&mut window, "from:bob", 2);
        pick(&mut window, copy::controls::FILTER_UNREAD);
        window.until("the header holds both operators", |h| {
            chips(h) == ["from:bob", "is:unread"]
        });
        until_rows(&mut window, "only the unread one of Bob's", &[CONTRACT]);
        pick(&mut window, copy::controls::CLEAR_FILTERS);
        window.until("Clear Filters leaves from:bob", |h| {
            chips(h) == ["from:bob"]
        });
        until_rows(&mut window, "both of Bob's again", &[CONTRACT, RECEIPTS]);
    });
}

/// A search is put in another order, which goes with it: the next one is newest first again.
#[test]
fn a_search_is_sorted_and_held_to_a_mailbox_from_the_menu() {
    crate::lane(async move {
        let mut window = Window::open(seeded).await;
        search(&mut window, "from:bob", 2);
        until_rows(&mut window, "newest first", &[CONTRACT, RECEIPTS]);

        let [oldest_first, _] = copy::menus::sort_dirs(mail_domain::Property::Date);
        pick_under(&mut window, copy::menus::SORT_BY, oldest_first);
        until_rows(&mut window, "oldest first", &[RECEIPTS, CONTRACT]);

        pick_under(&mut window, copy::menus::IN_PLACE, copy::titles::INBOX);
        window.until("the search is held to the Inbox", |h| {
            chips(h) == ["from:bob", "in:inbox"]
        });
        until_rows(&mut window, "still oldest first", &[RECEIPTS, CONTRACT]);
        pick_under(&mut window, copy::menus::IN_PLACE, copy::titles::SENT);
        window.until("Sent takes the Inbox's place", |h| {
            chips(h) == ["from:bob", "in:sent"]
        });

        window.click(&format!(
            ".list-head [aria-label=\"{}\"]",
            copy::aria::CLEAR_SEARCH
        ));
        window.until("the search goes", |h| chips(h).is_empty());
        search(&mut window, "from:bob", 2);
        until_rows(&mut window, "newest first again", &[CONTRACT, RECEIPTS]);
    });
}

/// Search… on a place's row opens the panel with the place in its field and the keyboard after
/// it, and Escape leaves the list as it was.
#[test]
fn a_place_is_searched_from_its_row() {
    crate::lane(async move {
        let mut window = Window::open(seeded).await;
        window.until("the Inbox lists all six", |h| {
            h.count(".list .ds-thread") == 6
        });
        let field = ".ds-search-card input";
        let row = window.centre("[data-place=\"Archive\"]");
        window
            .harness
            .press(row, ui_components::base::press::PointerButton::Secondary);
        window.menu_item(copy::menus::SEARCH_FOR);
        window.until("the panel is up over the place", |h| {
            h.is_focused(field) && h.attr(field, "value").as_deref() == Some("in:archive ")
        });
        window.type_text("x");
        window.until("what is typed follows it", |h| {
            h.attr(field, "value").as_deref() == Some("in:archive x")
        });
        for _ in 0..3 {
            window.press(&[], Key::Escape, 1);
        }
        window.until("the Inbox is as it was", |h| {
            h.count(".ds-search-card") == 0 && h.count(".list .ds-thread") == 6
        });
    });
}
