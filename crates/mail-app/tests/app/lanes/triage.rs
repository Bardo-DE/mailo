//! Lane 7: triage. From the keyboard and the row menu: j and k walk the conversations, s stars,
//! m mutes, e archives, # trashes, and Ctrl-Z takes each back. Rows picked together (Ctrl-A,
//! Shift- and Ctrl-clicks, Shift-J and K) are acted on as one gesture by a key or the selection
//! bar, and one Ctrl-Z takes all of it back. Snooze until puts one away until its time; Move to…
//! offers the account's folders; in Trash, Delete Forever and Empty Trash ask first and offer no
//! Undo after.

use mail_core::Store;
use mail_core::fixtures::seed;
use mail_domain::{
    Change, ChangeId, Hue, MailboxRole, Mute, Patch, ProtoOp, Snooze, Star, ThreadSummary,
};
use mail_ui_kit::bin::{Bin, Destroying, Reach, words};
use mail_ui_model::copy;
use ui_components::prelude::{Point, Px};
use ui_harness::{Harness, Srgba};

use super::drive::{Drive, Key, PRIMARY};
use super::look::{conversation, inbox_at, listed};
use super::row_menu::{menu_names, open_row_menu, press_menu_item, row_action};
use super::window::{INBOX, Window, account, ms, row_of};

/// The list's row for `subject`, as `row_menu` takes it.
fn row_for(window: &Window, subject: &str) -> String {
    row_for_in(&window.harness, subject)
}

/// The `n`th item of the list.
pub(super) fn item(n: usize) -> String {
    format!(".list .ds-list-item[aria-posinset=\"{n}\"]")
}

/// Whether the reader shows `subject`.
pub(super) fn reading(harness: &ui_harness::Harness, subject: &str) -> bool {
    harness
        .text_of(".reader-head")
        .is_some_and(|head| head.contains(subject))
}

/// The subjects of the account's stored conversations `keep` holds for, newest first.
async fn stored_where(window: &Window, keep: impl Fn(&ThreadSummary) -> bool) -> Vec<String> {
    stored_in(&window.store, keep).await
}

/// The subjects of the account's conversations in `store` that `keep` keeps.
async fn stored_in(store: &Store, keep: impl Fn(&ThreadSummary) -> bool) -> Vec<String> {
    listed(
        store,
        mail_domain::Filter::Account(account()),
        jiff::Timestamp::now(),
    )
    .await
    .into_iter()
    .filter(|thread| keep(thread))
    .map(|thread| thread.subject)
    .collect()
}

/// Click the `n`th row at the start of its subject line with `held` down.
fn click_row(window: &mut Window, n: usize, held: &[Key]) {
    let line = format!("{} .ds-thread-sub", item(n));
    let rect = window
        .harness
        .rect(&line)
        .unwrap_or_else(|| panic!("{line} is not drawn"));
    window.harness.click_with(
        ui_components::prelude::Point {
            x: ui_components::prelude::Px(rect.origin.x.0 + 24.0),
            y: ui_components::prelude::Px(rect.origin.y.0 + rect.size.height.0 / 2.0),
        },
        held,
    );
    window.harness.advance(ms(300));
}

/// Which rows (1-based) are drawn selected, top to bottom.
pub(super) fn picked(window: &Window) -> Vec<usize> {
    (1..=window.harness.count(".list .ds-thread"))
        .filter(|n| {
            window
                .harness
                .attr(&format!("{} .ds-row", item(*n)), "aria-selected")
                .as_deref()
                == Some("true")
        })
        .collect()
}

/// Whether the list bar counts `count` picked rows.
fn counted(window: &Window, count: usize) -> bool {
    window
        .text(".list-col")
        .contains(&copy::status::selected(count))
}

/// The control whose accessible name is `name`.
fn labelled(name: &str) -> String {
    format!("[aria-label=\"{name}\"]")
}

/// The list bar's Empty Trash, which its alert's button is also called.
fn empty_trash() -> String {
    let all = Destroying {
        bin: Bin::Trash,
        reach: Reach::Everything,
        targets: Vec::new(),
        messages: 0,
    };
    words(&all).confirm
}

#[test]
fn the_keyboard_and_the_menus_walk_star_mute_archive_trash_and_undo() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let [first, second, third, fourth] = INBOX.map(|(_, subject)| subject);
        window.open_subject(first);

        // j and k: the next and the previous conversation open.
        window.press(&[], Key::Char('j'), 1);
        window.until("j opens the second", |h| reading(h, second));
        window.press(&[], Key::Char('j'), 1);
        window.until("j opens the third", |h| reading(h, third));
        window.press(&[], Key::Char('k'), 1);
        window.until("k opens the second again", |h| reading(h, second));

        // s stars the open one.
        window.press(&[], Key::Char('s'), 1);
        window
            .until_stored("s stars it", async |client| {
                conversation(client.source(), second).await.star == Star::Starred
            })
            .await;

        // m mutes it and marks its row, leaving it where it is; Ctrl-Z unmutes it.
        window.press(&[], Key::Char('m'), 1);
        window
            .until_stored("m mutes it", async |client| {
                conversation(client.source(), second).await.mute == Mute::Muted
            })
            .await;
        window.until("its row shows it is muted", |h| {
            h.count(&format!("{} [data-muted]", item(2))) == 1
        });
        assert_eq!(window.subjects(), [first, second, third, fourth]);
        window.press(&[PRIMARY], Key::Char('z'), 1);
        window
            .until_stored("Ctrl-Z unmutes it", async |client| {
                conversation(client.source(), second).await.mute != Mute::Muted
            })
            .await;

        // The reader's ⋯ mutes too, and offers Unmute once it is muted; m then unmutes.
        let more = format!(".reader-head {}", labelled(copy::aria::MORE));
        window.click(&more);
        window.menu_item(copy::menus::MUTE);
        window
            .until_stored("the reader's Mute mutes it", async |client| {
                conversation(client.source(), second).await.mute == Mute::Muted
            })
            .await;
        window.click(&more);
        window.until("the ⋯ offers Unmute", |h| {
            menu_names(h).iter().any(|name| name == copy::menus::UNMUTE)
        });
        window.press(&[], Key::Escape, 1);
        window.until("the menu goes", |h| h.count(".ds-menu") == 0);
        window.press(&[], Key::Char('m'), 1);
        window
            .until_stored("m unmutes it", async |client| {
                conversation(client.source(), second).await.mute != Mute::Muted
            })
            .await;

        // e archives it, with a toast that goes after its hold; Ctrl-Z brings it back.
        window.press(&[], Key::Char('e'), 1);
        // The row leaves on the press; the toast says it once the archive is written.
        window.until("e archives it", |h| row_of(h, second).is_none());
        window.until("archiving says so", |h| h.count(".ds-toast") == 1);
        let hold = ui_components::style::tokens::delay::DelayToken::ToastHold.delay();
        window.harness.advance(hold / 2);
        assert_eq!(
            window.harness.count(".ds-toast"),
            1,
            "the toast left before its hold"
        );
        window.harness.advance(hold);
        window.until("the toast goes", |h| h.count(".ds-toast") == 0);
        window.press(&[PRIMARY], Key::Char('z'), 1);
        window.until("Ctrl-Z brings it back", |h| row_of(h, second).is_some());
        assert_eq!(window.subjects(), [first, second, third, fourth]);

        // # moves the open one to the Trash; Ctrl-Z again.
        window.open_subject(third);
        window.press(&[], Key::Char('#'), 1);
        window.until("# trashes it", |h| row_of(h, third).is_none());
        window.press(&[PRIMARY], Key::Char('z'), 1);
        window.until("Ctrl-Z brings it back", |h| row_of(h, third).is_some());
        assert_eq!(window.subjects(), [first, second, third, fourth]);

        // Another row archived from its menu: the keyboard stays the window's, so e still archives
        // the open conversation.
        window.open_subject(first);
        let row = row_for(&window, third);
        row_action(&mut window.harness, &row, copy::menus::ARCHIVE);
        window.until("the menu's row leaves", |h| row_of(h, third).is_none());
        window.until("the window has the keyboard", |h| h.is_focused(".app"));
        window.press(&[], Key::Char('e'), 1);
        window.until("e archives the open one", |h| row_of(h, first).is_none());
        assert_eq!(window.subjects(), [second, fourth]);
    });
}

#[test]
fn rows_picked_together_are_acted_on_as_one_gesture_and_one_undo() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let subjects: Vec<&str> = INBOX.iter().map(|(_, subject)| *subject).collect();

        // Ctrl-A picks every row, Escape lets them go.
        assert!(picked(&window).is_empty(), "picked at the start");
        window.press(&[PRIMARY], Key::Char('a'), 1);
        assert_eq!(picked(&window), [1, 2, 3, 4]);
        assert!(counted(&window, 4), "the bar does not count them");
        window.press(&[], Key::Escape, 1);
        assert!(picked(&window).is_empty(), "Escape kept them");

        // Picked, then to Starred and back: the selection does not follow.
        window.press(&[PRIMARY], Key::Char('a'), 1);
        window.click("[data-place=\"Starred\"]");
        window.click("[data-place=\"Inbox\"]");
        window.until("the inbox is back", |h| {
            h.count(".list .ds-thread") == INBOX.len()
        });
        assert!(picked(&window).is_empty(), "the selection followed");

        // Shift-click picks a range from the open row, measured again from the same anchor; a plain
        // click lets it go.
        click_row(&mut window, 2, &[]);
        assert_eq!(picked(&window), [2], "a plain click selects its row");
        click_row(&mut window, 4, &[Key::Shift]);
        assert_eq!(picked(&window), [2, 3, 4], "Shift-click down");
        assert!(counted(&window, 3));
        click_row(&mut window, 1, &[Key::Shift]);
        assert_eq!(picked(&window), [1, 2], "Shift-click up");
        click_row(&mut window, 4, &[]);
        assert_eq!(picked(&window), [4], "a plain click after Shift-click");

        // Ctrl-click adds and takes away one row at a time, and opens nothing.
        click_row(&mut window, 1, &[]);
        click_row(&mut window, 3, &[PRIMARY]);
        click_row(&mut window, 4, &[PRIMARY]);
        assert_eq!(picked(&window), [1, 3, 4], "Ctrl-click adds");
        click_row(&mut window, 4, &[PRIMARY]);
        assert_eq!(picked(&window), [1, 3], "Ctrl-click takes away");
        // The plain click's conversation is still the open one once it has been read.
        window.until("Ctrl-click opened nothing", |h| reading(h, subjects[0]));

        // The bar's Star and Mute act on both; each is one Ctrl-Z.
        window.click(&labelled(&copy::aria::on_selected(copy::menus::STAR, 2)));
        window
            .until_stored("the bar stars both", async |client| {
                listed(
                    client.source(),
                    mail_domain::Filter::Account(account()),
                    jiff::Timestamp::now(),
                )
                .await
                .iter()
                .filter(|t| t.star == Star::Starred)
                .count()
                    == 2
            })
            .await;
        assert_eq!(
            stored_where(&window, |t| t.star == Star::Starred).await,
            [subjects[0], subjects[2]]
        );
        undo_once_kept(&mut window);
        // The undo goes through the client, which commits it a moment after the key.
        window
            .until_stored("one Ctrl-Z, both", async |client| {
                listed(
                    client.source(),
                    mail_domain::Filter::Account(account()),
                    jiff::Timestamp::now(),
                )
                .await
                .iter()
                .all(|t| t.star != Star::Starred)
            })
            .await;
        assert!(
            stored_where(&window, |t| t.star == Star::Starred)
                .await
                .is_empty(),
            "one Ctrl-Z, both"
        );
        window.click(&labelled(&copy::aria::on_selected(copy::menus::MUTE, 2)));
        window
            .until_stored("the bar mutes both", async |client| {
                listed(
                    client.source(),
                    mail_domain::Filter::Account(account()),
                    jiff::Timestamp::now(),
                )
                .await
                .iter()
                .filter(|t| t.mute == Mute::Muted)
                .count()
                    == 2
            })
            .await;
        assert_eq!(
            stored_where(&window, |t| t.mute == Mute::Muted).await,
            [subjects[0], subjects[2]]
        );
        undo_once_kept(&mut window);
        window
            .until_stored("one Ctrl-Z, both", async |client| {
                listed(
                    client.source(),
                    mail_domain::Filter::Account(account()),
                    jiff::Timestamp::now(),
                )
                .await
                .iter()
                .all(|t| t.mute != Mute::Muted)
            })
            .await;
        assert!(
            stored_where(&window, |t| t.mute == Mute::Muted)
                .await
                .is_empty(),
            "one Ctrl-Z, both"
        );

        // The bar's last button clears the pick, leaving the open row.
        window.click(&labelled(copy::aria::CLEAR_THE_SELECTION));
        assert_eq!(picked(&window), [1], "Clear left a pick");

        // Shift-J and Shift-K move the end of the range and open nothing on the way.
        click_row(&mut window, 2, &[]);
        window.press(&[Key::Shift], Key::Char('j'), 2);
        assert_eq!(picked(&window), [2, 3, 4], "Shift-J twice");
        window.press(&[Key::Shift], Key::Char('k'), 1);
        assert_eq!(picked(&window), [2, 3], "Shift-K");
        window.until("Shift-J opened nothing", |h| reading(h, subjects[1]));

        // e archives all three; one Ctrl-Z puts them all back, and is the whole entry.
        window.press(&[Key::Shift], Key::Char('j'), 1);
        window.press(&[], Key::Char('e'), 1);
        window.until("the three leave", |h| h.count(".list .ds-thread") == 1);
        window
            .until_stored("the three are archived", async |client| {
                inbox_at(client.source(), jiff::Timestamp::now()).await == [subjects[0]]
            })
            .await;
        undo_once_kept(&mut window);
        window.until("one Ctrl-Z brings all three back", |h| {
            h.count(".list .ds-thread") == INBOX.len()
        });
        assert_eq!(window.subjects(), subjects);
        window.press(&[PRIMARY], Key::Char('z'), 1);
        assert_eq!(
            inbox_at(&window.store, jiff::Timestamp::now()).await.len(),
            INBOX.len()
        );
    });
}

/// Snooze `subject` until tomorrow from its row's menu.
async fn snooze_until_tomorrow(window: &mut Window, subject: &str) -> jiff::Timestamp {
    let row = row_for(window, subject);
    row_action(&mut window.harness, &row, copy::menus::SNOOZE);
    window.menu_item(copy::menus::TOMORROW);
    window.until("the snoozed row leaves the inbox", |h| {
        row_of(h, subject).is_none()
    });
    window
        .until_stored("the snooze is stored", async |client| {
            matches!(
                conversation(client.source(), subject).await.snooze,
                Snooze::Until(_)
            )
        })
        .await;
    let Snooze::Until(at) = conversation(&window.store, subject).await.snooze else {
        panic!("{subject:?} is not snoozed");
    };
    at
}

/// Choose Time…: the wheels open on tomorrow morning with the keyboard on the day. The arrows, a
/// scroll and a drag turn them, Snooze or Return takes what they stand on, and Escape closes them
/// and snoozes nothing.
#[test]
fn a_time_picked_on_the_wheels_is_when_the_conversation_comes_back() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let subject = INBOX[3].1;
        let days = "[data-wheel=\"0\"]";
        let choose = |window: &mut Window, subject: &str| {
            let row = row_for(window, subject);
            row_action(&mut window.harness, &row, copy::menus::SNOOZE);
            window.menu_item(copy::menus::CHOOSE_TIME);
            window.until("the day has the keyboard", |h| h.is_focused(days));
        };
        choose(&mut window, subject);
        window.press(&[], Key::Escape, 1);
        window.until("Escape closes the picker", |h| h.count(days) == 0);
        assert!(row_of(&window.harness, subject).is_some());

        choose(&mut window, subject);
        window.press(&[], Key::Down, 1);
        // The hour turns by the arrows and by a scroll, the minute by a drag.
        let wheel = |name: &str| format!("[data-picked] [aria-label={name}]");
        window.press(&[], Key::Right, 1);
        window.until("Right moves to the hour", |h| {
            h.is_focused(&wheel(copy::aria::HOUR))
        });
        window.press(&[], Key::Down, 3);
        let hour = window.centre(&wheel(copy::aria::HOUR));
        window.harness.wheel(hour, Px(0.0), Px(-56.0));
        let from = window.centre(&wheel(copy::aria::MINUTE));
        let to = Point {
            x: from.x,
            y: Px(from.y.0 - 56.0),
        };
        window.harness.drag(from, to, 12);
        window.until("the wheels stand on ten past two", |h| {
            h.attr("[data-picked]", "data-picked")
                .is_some_and(|picked| picked.contains("T14:10"))
        });
        window.click("[data-when=take]");
        window.until("the snoozed row leaves the inbox", |h| {
            row_of(h, subject).is_none()
        });
        let zone = jiff::tz::TimeZone::system();
        let want = mail_logic::snooze::snooze_until("+2d", jiff::Timestamp::now(), &zone)
            .expect("a time")
            .to_zoned(zone.clone())
            .date();
        window
            .until_stored(
                "the day after tomorrow, at ten past two, is stored",
                async |client| match conversation(client.source(), subject).await.snooze {
                    Snooze::Until(at) => {
                        at.to_zoned(zone.clone()).datetime() == want.at(14, 10, 0, 0)
                    }
                    Snooze::Inactive => false,
                },
            )
            .await;

        // Return takes what the wheels stand on, from the wheel itself.
        let other = INBOX[2].1;
        choose(&mut window, other);
        window.press(&[], Key::Down, 1);
        window.press(&[], Key::Enter, 1);
        window.until("Return snoozes it", |h| row_of(h, other).is_none());
    });
}

#[test]
fn snooze_puts_a_conversation_away_until_its_time_and_pop_has_no_folder_to_move_to() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let subject = INBOX[3].1;
        let at = snooze_until_tomorrow(&mut window, subject).await;
        let now = jiff::Timestamp::now();
        assert!(
            at > now + jiff::SignedDuration::from_hours(1),
            "not tomorrow: {at}"
        );
        assert!(
            at < now + jiff::SignedDuration::from_hours(48),
            "not tomorrow: {at}"
        );
        assert!(
            !inbox_at(&window.store, at - jiff::SignedDuration::from_mins(1))
                .await
                .contains(&subject.to_owned()),
            "back before its time"
        );
        assert!(
            inbox_at(&window.store, at + jiff::SignedDuration::from_mins(1))
                .await
                .contains(&subject.to_owned()),
            "not back once its time has come"
        );

        // A POP3 account has no folders to move to.
        let row = row_for(&window, INBOX[0].1);
        open_row_menu(&mut window.harness, &row);
        press_menu_item(&mut window.harness, copy::menus::MOVE_TO);
        window.until("Move to offers nowhere to move it", |h| {
            h.count(".ds-pick-list") == 1 && h.count(".ds-pick-list-rows .ds-row") == 0
        });
        window.press(&[], Key::Escape, 1);
        assert_eq!(window.subjects().len(), INBOX.len() - 1, "something moved");
    });
}

#[test]
fn a_snoozed_conversation_comes_back_to_the_inbox_when_the_window_s_clock_passes_its_time() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let subject = INBOX[3].1;
        let at = snooze_until_tomorrow(&mut window, subject).await;
        let wait =
            std::time::Duration::try_from(at.duration_since(window.now())).unwrap_or_default();
        window.harness.wait(wait.as_millis() as u64 + 60_000);
        window.until("the conversation is back in the inbox", |h| {
            row_of(h, subject).is_some()
        });
    });
}

/// The deletions forever waiting in the outbox, each as how many server addresses it names.
async fn deletions(window: &Window) -> Vec<usize> {
    seed::outbox_ops(&window.store, &account())
        .await
        .into_iter()
        .filter_map(|op| match op {
            ProtoOp::Destroy { remotes } => Some(remotes.len()),
            _ => None,
        })
        .collect()
}

#[test]
fn in_trash_a_row_is_deleted_forever_and_the_trash_emptied_only_once_asked() {
    crate::lane(async move {
        // The last three conversations already in Trash, as an earlier move left them.
        let mut window = Window::open(async |store| {
            let mut changes = Vec::new();
            for (_, subject) in &INBOX[1..] {
                let thread = conversation(store, subject).await.id;
                let messages = mail_core::fixtures::in_read!(store, |read| {
                    mail_core::read::thread(&mut read, thread)
                        .await
                        .expect("the conversation reads")
                        .expect("the conversation")
                        .messages
                });
                changes.extend(
                    messages
                        .into_iter()
                        .map(|message| Change::MessageMailbox(message, MailboxRole::Trash)),
                );
            }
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
            .expect("filed in Trash"));
        })
        .await;
        let alert = ".ds-alert";
        let in_trash = async |store: &Store| {
            stored_in(store, |t| t.mailboxes.contains(MailboxRole::Trash))
                .await
                .len()
        };

        // Outside Trash, deleting is a move to Trash and nothing offers Delete Forever.
        open_row_menu(&mut window.harness, &item(1));
        let offered = menu_names(&window.harness);
        assert!(offered.iter().any(|op| op == copy::menus::MOVE_TO_TRASH));
        assert!(!offered.iter().any(|op| op == copy::menus::DELETE_FOREVER));
        window.press(&[], Key::Escape, 1);

        // In Trash, a row's Delete Forever asks first, then takes only that row, with no Undo.
        window.click("[data-place=\"Trash\"]");
        window.until("Trash shows its three", |h| {
            h.count(".list .ds-thread") == 3
        });
        row_action(&mut window.harness, &item(2), copy::menus::DELETE_FOREVER);
        window.until("the alert asks", |h| h.count(alert) == 1);
        assert_eq!(
            in_trash(&window.store).await,
            3,
            "deleted before it was answered"
        );
        window.click(&format!("{alert} {}", labelled(copy::aria::DELETE_FOREVER)));
        window.until("the row goes", |h| h.count(".list .ds-thread") == 2);
        window
            .until_stored("the row is deleted", async |client| {
                in_trash(client.source()).await == 2
            })
            .await;
        assert_eq!(
            window.harness.count(".ds-toast-tab"),
            0,
            "an Undo is offered"
        );

        // Empty Trash asks; Escape answers no, and the second ask is answered yes.
        let empty = format!(".list-col {}", labelled(&empty_trash()));
        window.click(&empty);
        window.until("the alert asks", |h| h.count(alert) == 1);
        window.press(&[], Key::Escape, 1);
        window.until("Escape answers no", |h| h.count(alert) == 0);
        assert_eq!(in_trash(&window.store).await, 2);
        window.click(&empty);
        window.click(&format!("{alert} {}", labelled(&empty_trash())));
        window.until("the list empties", |h| h.count(".list .ds-thread") == 0);
        window
            .until_stored("the trash is emptied", async |client| {
                in_trash(client.source()).await == 0
            })
            .await;
        assert_eq!(
            inbox_at(&window.store, jiff::Timestamp::now()).await,
            [INBOX[0].1],
            "the inbox is untouched"
        );
        assert_eq!(deletions(&window).await, [1, 1, 1], "one per conversation");
        assert_eq!(
            window.harness.count(".ds-toast-tab"),
            0,
            "an Undo is offered"
        );
        window.press(&[PRIMARY], Key::Char('z'), 1);
        assert_eq!(
            in_trash(&window.store).await,
            0,
            "Ctrl-Z took something back"
        );
    });
}

/// A click on a row only opens it, wherever on the row it lands: at 70% of its width, where a
/// strip of actions once stood and a pointer that had just arrived clicked Archive or Trash, the
/// conversation opens and nothing leaves the list. A right click only opens the row's menu, at
/// the pointer: the conversation neither leaves nor opens.
#[test]
fn a_click_on_a_row_opens_it_and_a_right_click_only_opens_its_menu_at_the_pointer() {
    crate::lane(async move {
        use ui_components::prelude::{Point, Px};
        let mut window = Window::open(async |_| {}).await;
        let first = window.text(&format!("{} .ds-thread-sub", item(1)));
        assert!(!first.is_empty(), "the first row reads no subject");
        let first = first.as_str();
        let rows = window.subjects();
        let any_open = |window: &Window| INBOX.iter().any(|(_, s)| reading(&window.harness, s));
        assert!(
            !any_open(&window),
            "a conversation is open before any click"
        );

        // A right click: the menu, at the pointer, and nothing else.
        let line = format!("{} .ds-thread-sub", item(1));
        let at = window.centre(&line);
        window
            .harness
            .press(at, ui_components::base::press::PointerButton::Secondary);
        window.until("the right click opens the row's menu", |h| {
            h.count(".ds-menu .ds-menu-item") > 0
        });
        let menu = window.harness.rect(".ds-menu").expect("the menu is drawn");
        assert!(
            (menu.origin.x.0 - at.x.0).abs() < 24.0,
            "the menu {menu:?} does not hang at the pointer {at:?}"
        );
        window.harness.advance(ms(300));
        assert_eq!(window.subjects(), rows, "the right click acted on a row");
        assert!(
            !any_open(&window),
            "the right click opened the conversation"
        );
        window.press(&[], Key::Escape, 1);
        window.until("Escape closes the menu", |h| h.count(".ds-menu") == 0);

        // A click at 70% of the row's width opens it, and acts on nothing.
        let row = window
            .harness
            .rect(&item(1))
            .expect("the first row is drawn");
        let at = Point {
            x: Px(row.origin.x.0 + row.size.width.0 * 0.7),
            y: Px(row.origin.y.0 + row.size.height.0 / 2.0),
        };
        window.harness.pointer_move(at);
        window.harness.click(at);
        window.until("the click opens the conversation", |h| reading(h, first));
        window.harness.advance(ms(300));
        assert_eq!(window.subjects(), rows, "the click acted on a row");
        assert_eq!(
            stored_where(&window, |thread| thread.subject == first)
                .await
                .len(),
            1,
            "the click moved the conversation out of the account"
        );
    });
}

/// The ink of the star on `subject`'s row and of the flag before the reader's subject.
fn flag_inks(harness: &Harness, subject: &str) -> (Srgba, Srgba) {
    let star = format!("{} .ds-star", row_for_in(harness, subject));
    (
        harness.ink_of(&star).expect("the row's star is drawn"),
        harness
            .ink_of(".reader-head .flag-mark")
            .expect("the reader's flag is drawn"),
    )
}

/// Flag ▸ in a row's menu flags the conversation in a colour: the row's star wears it, the
/// reader's flag before the subject says it, and Clear Flag takes the flag and its colour away.
#[test]
fn a_row_is_flagged_orange_from_its_menu_and_cleared_again() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let subject = INBOX[1].1;
        let row = row_for(&window, subject);
        assert_eq!(
            window.harness.attr(&format!("{row} .row"), "data-hue"),
            None,
            "an unflagged row wears a colour"
        );

        open_row_menu(&mut window.harness, &row);
        window.submenu_item(copy::menus::FLAG, copy::menus::hue(Hue::Orange));
        window
            .until_stored("Orange flags it orange", async |client| {
                let thread = conversation(client.source(), subject).await;
                thread.star == Star::Starred && thread.flag == Hue::Orange
            })
            .await;
        window.until("its row wears orange", |h| {
            h.attr(&format!("{} .row", row_for_in(h, subject)), "data-hue")
                .as_deref()
                == Some("orange")
        });

        window.open_subject(subject);
        window.until("the reader says it is flagged orange", |h| {
            h.attr(".reader-head .flag-mark", "aria-label").as_deref()
                == Some(copy::aria::flagged(Hue::Orange).as_str())
        });
        window.harness.advance(ms(300));
        let orange = flag_inks(&window.harness, subject);

        let row = row_for(&window, subject);
        open_row_menu(&mut window.harness, &row);
        window.submenu_item(copy::menus::FLAG, copy::menus::hue(Hue::Blue));
        window.until("the reader says it is flagged blue", |h| {
            h.attr(".reader-head .flag-mark", "aria-label").as_deref()
                == Some(copy::aria::flagged(Hue::Blue).as_str())
        });
        window.until("its row wears blue", |h| {
            h.attr(&format!("{} .row", row_for_in(h, subject)), "data-hue")
                .as_deref()
                == Some("blue")
        });
        window.harness.advance(ms(300));
        let blue = flag_inks(&window.harness, subject);
        assert_ne!(orange.0, blue.0, "the row's star is one colour for both");
        assert_ne!(orange.1, blue.1, "the reader's flag is one colour for both");

        let row = row_for(&window, subject);
        open_row_menu(&mut window.harness, &row);
        window.submenu_item(copy::menus::FLAG, copy::menus::CLEAR_FLAG);
        window
            .until_stored("Clear Flag unflags it", async |client| {
                conversation(client.source(), subject).await.star == Star::Unstarred
            })
            .await;
        window.until("its row wears no colour", |h| {
            h.attr(&format!("{} .row", row_for_in(h, subject)), "data-hue")
                .is_none()
        });
        window.until("the reader says it is not flagged", |h| {
            h.count(".reader-head .flag-mark") == 0
        });
    });
}

/// Ctrl-Z once the last gesture is kept: its undo goes on the stack when the client is done
/// with it, a moment after the store shows the write, and its toast offering Undo says so.
fn undo_once_kept(window: &mut Window) {
    window.until("the gesture's toast offers Undo", |h| {
        ["entering", "present"].iter().any(|presence| {
            h.count(&format!(
                ".ds-toast[data-presence={presence}] .ds-toast-action"
            )) == 1
        })
    });
    window.press(&[PRIMARY], Key::Char('z'), 1);
}

/// The list's item reading `subject`, from the harness alone.
fn row_for_in(harness: &ui_harness::Harness, subject: &str) -> String {
    item(row_of(harness, subject).unwrap_or_else(|| panic!("no row reads {subject:?}")))
}
