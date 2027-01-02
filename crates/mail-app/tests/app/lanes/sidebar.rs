//! Lane 13: the sidebar. A right click on the account's tile opens its own menu, not the Space's
//! around it; a Space's name opens the Space's menu only on a right click, where Edit Space… asks
//! for its page in Settings and Delete Space… asks first, Escape keeping the Space; a folder's
//! rename ends with Escape, or by going to another folder, writing nothing; a hidden sidebar
//! comes back from the head of the list. Two fingers moving sideways over the sidebar go to the
//! Space beside this one, one a gesture; moving down they scroll its lists, as before. Copy to…
//! puts a conversation in a folder of its account and leaves it where it was, so both list it,
//! and Ctrl-Z takes the copy back.

use mail_core::Store;
use mail_core::fixtures::seed;
use mail_domain::{AccountCaps, ArchiveMeans, ProtoOp, presets};
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::settings_at::{OpenSettings, SettingsAt, SettingsWindows};
use mail_ui_kit::space::{self, Mail};
use mail_ui_model::copy;
use std::sync::{Arc, Mutex};
use ui_components::base::geometry::units::Px;
use ui_components::base::press::PointerButton;
use ui_components::host::gesture::GesturePhase;
use ui_harness::Input;

use super::drive::{Drive, Key, PRIMARY};
use super::hands::{menu_item, ms, text};
use super::row_menu::{menu_names, row_action};
use super::window::{INBOX, Window, account, row_of};
use crate::lanes::seed::ME;

/// A folder of the account's, and another beside it.
const PROJECTS: &str = "Projects";
const RECEIPTS: &str = "Receipts";

/// The account as an IMAP account whose folders have been listed.
async fn with_folders(store: &Store) {
    let manual = presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.nowhere.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let preset = presets::manual(ME, &manual, jiff::Timestamp::now());
    // The account is there already: this replaces its plan and its capabilities.
    seed::add_planned(store, &account(), &preset.plan, Some(&preset.expected_caps)).await;
    seed::folders(store, &account(), &["INBOX", PROJECTS, RECEIPTS]).await;
}

/// Every place the window asked the Settings window to open at.
#[derive(Default)]
struct Asks(Mutex<Vec<Option<SettingsAt>>>);

impl OpenSettings for Asks {
    fn open(&self, at: Option<SettingsAt>) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(at);
    }
}

/// How many Spaces the foot draws: a dot each, or, with one Space, none.
fn spaces_drawn(window: &Window) -> usize {
    window.harness.count(".ds-spaces-dots > *").max(1)
}

/// Right-click `selector` and wait for a menu.
fn right_click(window: &mut Window, selector: &str) {
    let at = window.centre(selector);
    window.harness.press(at, PointerButton::Secondary);
    window.until("a menu opens", |h| h.count(".ds-menu .ds-menu-item") > 0);
}

/// The open menu's last row's label.
fn last_row(window: &Window) -> String {
    menu_names(&window.harness).pop().unwrap_or_default()
}

#[test]
fn the_sidebar_s_tiles_spaces_and_folders_answer_their_menus() {
    crate::lane(async move {
        let asks = Arc::new(Asks::default());
        let first = Arc::new(Mutex::new(None));
        let mut window = Window::open_with(jiff::Timestamp::now(), with_folders, {
            let asks = Arc::clone(&asks);
            let first = Arc::clone(&first);
            move |dir, contexts| {
                let two = space::built(
                    (1..=2)
                        .map(|n| {
                            let look = ui_components::prelude::SpaceLook::default();
                            (format!("Space {n}"), look, Mail::of(vec![account()]))
                        })
                        .collect(),
                    0,
                );
                *first.lock().unwrap_or_else(|e| e.into_inner()) = Some(two.current().id);
                let dirs = WindowDirs {
                    config: dir.join("config"),
                    state: dir.join("state"),
                };
                space::save(Some(&dirs), &two).expect("the Spaces are written");
                contexts.with(SettingsWindows(asks as Arc<dyn OpenSettings>))
            }
        })
        .await;
        assert_eq!(spaces_drawn(&window), 2, "not two Spaces");

        // The account's tile: its own menu, and not the Space's around it as well.
        let tile = format!(
            "[role=\"group\"][aria-label=\"{}\"] [aria-label^=\"{ME}\"]",
            copy::aria::ACCOUNTS_IN_SPACE
        );
        right_click(&mut window, &tile);
        assert_eq!(window.harness.count(".ds-menu"), 1, "two menus opened");
        assert_eq!(
            menu_names(&window.harness),
            [
                copy::menus::SEARCH_FOR,
                copy::menus::SYNC_NOW,
                copy::menus::REMOVE_FROM_SPACE,
                copy::menus::ACCOUNT_SETTINGS
            ]
        );
        window.press(&[], Key::Escape, 1);
        window.until("Escape closes it", |h| h.count(".ds-menu") == 0);

        // The Space's name: a left click opens nothing, a right click its menu, whose Edit Space…
        // asks Settings for the Space's page and opens nothing here.
        let name = ".ds-space-head";
        window.click(name);
        assert_eq!(
            window.harness.count(".ds-menu"),
            0,
            "a left click opened a menu"
        );
        right_click(&mut window, name);
        window.click(".ds-menu-item:first-child");
        window.until("the menu goes", |h| h.count(".ds-menu") == 0);
        assert_eq!(window.harness.count(".ds-sheet"), 0, "a sheet opened here");
        let first = first
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .expect("the first Space");
        assert_eq!(
            *asks.0.lock().unwrap_or_else(|e| e.into_inner()),
            [Some(SettingsAt::Space(first))]
        );

        // Delete Space… asks; Escape keeps the Space; asked again and confirmed, it goes.
        let asking = ".ds-alert[data-style=critical]";
        right_click(&mut window, name);
        assert_eq!(last_row(&window), copy::controls::DELETE_SPACE);
        menu_item(&mut window.harness, copy::controls::DELETE_SPACE);
        window.until("it asks", |h| h.count(asking) == 1);
        window.press(&[], Key::Escape, 1);
        window.until("Escape closes the question", |h| h.count(asking) == 0);
        assert_eq!(spaces_drawn(&window), 2, "Escape removed the Space");
        right_click(&mut window, name);
        menu_item(&mut window.harness, copy::controls::DELETE_SPACE);
        window.until("it asks again", |h| h.count(asking) == 1);
        window.click(&format!(
            "{asking} .ds-alert-slot:nth-child(1) > .ds-button"
        ));
        window.until("the Space goes", |h| {
            h.count(asking) == 0 && h.count(".ds-spaces-dots > *") == 0
        });

        // The one Space left offers no Delete.
        right_click(&mut window, name);
        assert_eq!(last_row(&window), copy::controls::NEW_SPACE_ROW);
        window.press(&[], Key::Escape, 1);
        window.until("the menu goes", |h| h.count(".ds-menu") == 0);

        // A folder's rename, begun from its menu: Escape ends it, and so does going to another
        // folder, and neither writes the name.
        let renaming = format!(
            ".ds-row input[aria-label=\"{}\"]",
            copy::fields::FOLDER_NAME
        );
        let begin = |window: &mut Window| {
            right_click(window, &format!(".ds-row[data-place=\"{PROJECTS}\"]"));
            menu_item(&mut window.harness, copy::menus::RENAME);
            window.until("the rename field has its name selected", |h| {
                h.count(".ds-menu") == 0
                    && h.is_focused(&renaming)
                    && h.selected_text(&renaming).as_deref() == Some(PROJECTS)
            });
        };
        let folders = async |window: &Window| -> Vec<String> {
            window
                .client
                .stored()
                .folders(account())
                .await
                .expect("the folders")
                .into_iter()
                .map(|folder| folder.path)
                .collect()
        };
        begin(&mut window);
        window.press(&[], Key::Escape, 1);
        window.until("Escape ends it", |h| h.count(&renaming) == 0);
        assert!(folders(&window).await.contains(&PROJECTS.to_owned()));
        begin(&mut window);
        window.click(&format!(".ds-row[data-place=\"{RECEIPTS}\"]"));
        window.until("going elsewhere ends it", |h| h.count(&renaming) == 0);
        assert!(folders(&window).await.contains(&PROJECTS.to_owned()));

        // Hide Sidebar, a row of the foot's menu, leaves a way back at the head of the list.
        let more = format!(
            ".ds-spaces-foot [aria-label=\"{}\"]",
            copy::aria::SIDEBAR_MENU
        );
        let show = format!(".list-head [aria-label=\"{}\"]", copy::aria::SHOW_SIDEBAR);
        assert_eq!(
            window.harness.count(&show),
            0,
            "a way back with the sidebar shown"
        );
        window.click(&more);
        menu_item(&mut window.harness, copy::menus::HIDE_SIDEBAR);
        window.until("the sidebar hides", |h| h.count(&show) == 1);
        window.click(&show);
        window.until("the sidebar comes back", |h| {
            h.count(&show) == 0 && h.rect(".side").is_some_and(|r| r.size.width.0 > 100.0)
        });
    });
}

/// Edit Label… has the label's name, selected: Escape leaves it, Return keeps what was typed.
#[test]
fn a_label_is_renamed_where_its_colour_is_picked() {
    crate::lane(async move {
        let mut window = Window::open(async |store| {
            seed::label(store, &account(), "Travel").await;
        })
        .await;
        let row = |name: &str| format!(".ds-row[data-place=\"{name}\"]");
        let field = format!(
            "[data-label-editor] input[aria-label=\"{}\"]",
            copy::fields::NAME
        );
        let begin = |window: &mut Window| {
            right_click(window, &row("Travel"));
            menu_item(&mut window.harness, copy::menus::EDIT_LABEL);
            window.until("the name has the keyboard, selected", |h| {
                h.is_focused(&field) && h.selected_text(&field).as_deref() == Some("Travel")
            });
        };
        begin(&mut window);
        window.type_text("Trips");
        window.press(&[], Key::Escape, 1);
        window.until("Escape closes it", |h| h.count(&field) == 0);
        assert_eq!(window.harness.count(&row("Travel")), 1);

        begin(&mut window);
        window.type_text("Trips\n");
        window.until("the row has the new name", |h| {
            h.count(&field) == 0 && h.count(&row("Trips")) == 1 && h.count(&row("Travel")) == 0
        });
    });
}

/// The sidebar's head, which names the Space on screen.
const SPACE_HEAD: &str = ".side .ds-space-head";

/// The name of the Space on screen, as the sidebar's head says it.
fn space_on_screen(window: &Window) -> String {
    window.text(SPACE_HEAD)
}

/// Two fingers moving `dx`, `dy` a frame over the sidebar's lists, `frames` times, then the hand
/// still for long enough that the next gesture is a new one.
fn swipe(window: &mut Window, dx: f32, dy: f32, frames: usize) {
    let at = window.centre(".side .slide");
    for _ in 0..frames {
        window.harness.wheel(at, Px(dx), Px(dy));
        window.harness.advance(ms(16));
    }
    window.harness.advance(ms(400));
}

#[test]
fn a_sideways_swipe_over_the_sidebar_moves_one_space_and_a_scroll_down_does_not() {
    crate::lane(async move {
        let ids = Arc::new(Mutex::new(Vec::new()));
        let mut window = Window::open_with(jiff::Timestamp::now(), with_folders, {
            let ids = Arc::clone(&ids);
            move |dir, contexts| {
                let two = space::built(
                    (1..=2)
                        .map(|n| {
                            let look = ui_components::prelude::SpaceLook::default();
                            (format!("Space {n}"), look, Mail::of(vec![account()]))
                        })
                        .collect(),
                    0,
                );
                *ids.lock().unwrap_or_else(|e| e.into_inner()) =
                    two.list().iter().map(|space| space.id).collect();
                let dirs = WindowDirs {
                    config: dir.join("config"),
                    state: dir.join("state"),
                };
                space::save(Some(&dirs), &two).expect("the Spaces are written");
                contexts
            }
        })
        .await;
        let ids = ids.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let stored = |dirs: &WindowDirs| space::stored(dirs).map(|spaces| spaces.current().id);
        assert_eq!(space_on_screen(&window), "Space 1");

        // Down, and down with a drift sideways: the lists', never a switch.
        swipe(&mut window, 0.0, -30.0, 12);
        swipe(&mut window, -4.0, -30.0, 12);
        assert_eq!(
            space_on_screen(&window),
            "Space 1",
            "a scroll down switched"
        );

        // Towards the left, before the first Space: it stretches and stays.
        swipe(&mut window, 30.0, 0.0, 12);
        assert_eq!(
            space_on_screen(&window),
            "Space 1",
            "a Space before the first"
        );

        // The content carried to the left, a long swipe with its momentum after: the next Space,
        // and only that one, as a click on its dot would.
        swipe(&mut window, -30.0, 0.0, 40);
        window.until("the swipe switches", |h| text(h, SPACE_HEAD) == "Space 2");
        let dirs = window.dirs();
        let second = ids.get(1).copied();
        window.until("the switch is kept", move |_| stored(&dirs) == second);
        assert_eq!(
            window.harness.count(".side .slide.a-slide-r"),
            1,
            "it slides in from the right"
        );

        // And back again, the other way.
        swipe(&mut window, 30.0, 0.0, 12);
        window.until("the swipe back switches", |h| {
            text(h, SPACE_HEAD) == "Space 1"
        });
        let dirs = window.dirs();
        let first = ids.first().copied();
        window.until("the switch back is kept", move |_| stored(&dirs) == first);
        assert_eq!(window.harness.count(".side .slide.a-slide-l"), 1);
        // At rest, nothing is carried.
        assert_eq!(window.harness.count(".side [data-swipe]"), 0);
    });
}

/// Fingers touching down outside the sidebar while a swipe's momentum is still running end that
/// swipe: what follows is the list's own scroll, which never switches a Space.
#[test]
fn fingers_down_elsewhere_end_a_swipe_the_momentum_would_have_switched() {
    crate::lane(async move {
        let mut window =
            Window::open_with(jiff::Timestamp::now(), with_folders, |dir, contexts| {
                let two = space::built(
                    (1..=2)
                        .map(|n| {
                            let look = ui_components::prelude::SpaceLook::default();
                            (format!("Space {n}"), look, Mail::of(vec![account()]))
                        })
                        .collect(),
                    0,
                );
                let dirs = WindowDirs {
                    config: dir.join("config"),
                    state: dir.join("state"),
                };
                space::save(Some(&dirs), &two).expect("the Spaces are written");
                contexts
            })
            .await;
        assert_eq!(space_on_screen(&window), "Space 1");
        let side = window.centre(".side .slide");
        let elsewhere = window.centre(".list");
        // A short swipe over the sidebar, not yet far enough to switch.
        for phase in [
            GesturePhase::Began,
            GesturePhase::Changed,
            GesturePhase::Changed,
        ] {
            window
                .harness
                .send(Input::fingers(side, Px(-6.0), Px(0.0), phase));
            window.harness.advance(ms(16));
        }
        // New fingers elsewhere, and the sideways run that would have carried the old swipe over.
        window.harness.send(Input::fingers(
            elsewhere,
            Px(0.0),
            Px(0.0),
            GesturePhase::Began,
        ));
        for _ in 0..30 {
            window.harness.send(Input::fingers(
                elsewhere,
                Px(-30.0),
                Px(0.0),
                GesturePhase::Changed,
            ));
            window.harness.advance(ms(16));
        }
        window.harness.advance(ms(400));
        assert_eq!(
            space_on_screen(&window),
            "Space 1",
            "fingers down elsewhere did not end the swipe"
        );
    });
}

/// [`with_folders`], once a sync has found the account's server files into folders: a copy into
/// one is something the server is told.
async fn filing_into_folders(store: &Store) {
    with_folders(store).await;
    let caps = AccountCaps {
        archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
        ..mail_core::sync::caps_of(store, account())
            .await
            .expect("the capabilities")
    };
    seed::set_caps(store, &account(), &caps).await;
    // The seeded mail came in by POP, which names no folder; a server that files into folders
    // holds each message in its INBOX, and a folder lists a message by an address in a folder.
    for (uid, message) in (1..).zip(seed::message_ids(store, &account()).await) {
        let at = mail_domain::RemoteRef::Imap {
            mailbox: "INBOX".to_owned(),
            uidvalidity: 1,
            uid,
        };
        seed::remote_at(store, &account(), &at, message).await;
    }
}

/// The copies waiting for the server, by folder.
async fn copies(window: &Window) -> Vec<String> {
    copies_in(&window.store).await
}

/// [`copies`], of `store`.
async fn copies_in(store: &Store) -> Vec<String> {
    seed::outbox_ops(store, &account())
        .await
        .into_iter()
        .filter_map(|op| match op {
            ProtoOp::Copy { folder, .. } => Some(folder),
            _ => None,
        })
        .collect()
}

#[test]
fn copy_to_lists_a_conversation_in_the_folder_and_where_it_was_and_undo_takes_the_copy_back() {
    crate::lane(async move {
        let mut window = Window::open(filing_into_folders).await;
        let subject = INBOX[1].1;
        window.until("the inbox lists it", |h| row_of(h, subject).is_some());
        let inbox = window.subjects();

        // Copy to…, from the row's menu: the account's own folders, under its address.
        let row = format!(
            ".list .ds-list-item[aria-posinset=\"{}\"]",
            row_of(&window.harness, subject).unwrap_or_default()
        );
        row_action(&mut window.harness, &row, copy::menus::COPY_TO);
        window.until("Copy to offers the account's folders", |h| {
            h.count(".ds-pick-list") == 1 && h.count(".ds-pick-list-rows .ds-row") == 2
        });
        let offered = window.text(".ds-pick-list");
        assert!(
            offered.contains(&copy::menus::copy_within(ME)),
            "it does not say whose folders these are: {offered}"
        );
        window.type_text(&format!("{PROJECTS}\n"));
        window.until("the copy is queued and the picker gone", |h| {
            h.count(".ds-pick-list") == 0
        });
        window
            .until_stored("the copy is queued", async |client| {
                !copies_in(client.source()).await.is_empty()
            })
            .await;
        assert_eq!(
            copies(&window).await,
            [PROJECTS],
            "the server was not asked to copy it"
        );
        assert_eq!(
            window.subjects(),
            inbox,
            "the copy took it out of the inbox"
        );

        // Projects lists it now, beside the inbox. Its place joins the sidebar as the copy is made,
        // and moves the rows under it: only then does a click find what it is aimed at.
        window.until("the sidebar has the place", |h| {
            h.count(&format!(".ds-row[data-place=\"{PROJECTS}\"]")) == 1
        });
        window.click(&format!(".ds-row[data-place=\"{PROJECTS}\"]"));
        window.until("Projects lists the copy", |h| {
            row_of(h, subject).is_some() && h.count(".list .ds-list-item") == 1
        });

        // Ctrl-Z: out of Projects, and the server never hears of it.
        window.press(&[PRIMARY], Key::Char('z'), 1);
        window.until("the undo takes it out of Projects", |h| {
            row_of(h, subject).is_none()
        });
        window
            .until_stored("the undo drops the queued copy", async |client| {
                copies_in(client.source()).await.is_empty()
            })
            .await;
    });
}
