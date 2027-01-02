//! Lane 13b: the sidebar follows the accounts it is for. Two accounts with labels, one with a
//! folder, in one Space; after each step the Labels section, the Folders section and their
//! badges are what the store holds for the accounts in scope, and nothing of an account that
//! left it:
//!
//! - every account taken out of the Space, one by one, from its tile's menu;
//! - every account removed from the app, from a terminal;
//! - each tile pressed, then another Space;
//! - every message read, then every message deleted;
//! - Drafts opened, over each of those scopes.

use mail_core::client::Client;
use mail_core::fixtures::seed;
use mail_core::{Arrival, Store};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::scope::Scope;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::space::{self, Mail};
use mail_ui_model::copy;
use ui_harness::Harness;

use super::drive::{Drive, Key, PRIMARY};
use super::hands::menu_item;
use super::window::{Window, account, hours_ago, ms};
use crate::lanes::seed::ME;

/// The second account's address.
const YOU: &str = "you@example.test";
/// The first account's label, on one of its conversations.
const TRAVEL: &str = "Travel";
/// The second account's label, on its inbox conversation.
const WORK: &str = "Work";
/// The second account's folder, which holds a conversation of its own.
const PROJECTS: &str = "Projects";

/// The second account.
fn other() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b2"))
}

/// One message into `account`'s IMAP folder `path`, the `uid`th there.
async fn deliver_to(store: &Store, account: AccountId, path: &str, uid: u32, subject: &str) {
    let raw = format!(
        "From: Sam <sam@example.test>\r\nTo: <{YOU}>\r\nSubject: {subject}\r\nDate: {}\r\n\
         Message-ID: <{path}{uid}@example.test>\r\n\r\nThe body of {subject}.\r\n",
        hours_ago(1)
    );
    // A folder of the person's files its mail as Archive, as a sync does.
    let role = if path == "INBOX" {
        MailboxRole::Inbox
    } else {
        MailboxRole::Archive
    };
    mail_core::absorb_into(
        store,
        account.clone(),
        mail_core::Destination {
            mailbox: MailboxRef {
                account,
                path: path.to_owned(),
            },
            role,
            came: mail_core::Came::Kept,
        },
        None,
        vec![Arrival {
            remote: RemoteRef::Imap {
                mailbox: path.to_owned(),
                uidvalidity: 1,
                uid,
            },
            raw: raw.into_bytes(),
        }],
        false,
        jiff::Timestamp::now(),
    )
    .await
    .expect("the message is absorbed");
}

/// The conversations `query` lists.
async fn listed(store: &Store, query: Query) -> Vec<ThreadSummary> {
    mail_core::fixtures::in_read!(store, |read| {
        mail_core::read::threads(&mut read, &query, jiff::Timestamp::now())
            .await
            .expect("the conversations")
            .items
    })
}

/// Every conversation of `account`'s.
async fn threads_of(store: &Store, account: AccountId) -> Vec<ThreadId> {
    listed(
        store,
        Query {
            filter: Filter::Account(account),
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq {
                after: None,
                limit: 100,
            },
        },
    )
    .await
    .into_iter()
    .map(|summary| summary.id)
    .collect()
}

/// The conversation called `subject`.
async fn thread_called(store: &Store, subject: &str) -> ThreadId {
    listed(
        store,
        Query {
            filter: Filter::Subject(TextMatch::Contains(subject.to_owned())),
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq {
                after: None,
                limit: 1,
            },
        },
    )
    .await
    .first()
    .map(|summary| summary.id)
    .unwrap_or_else(|| panic!("no conversation called {subject:?}"))
}

/// `op` on `thread`, as the window would do it.
async fn act(store: &Store, thread: ThreadId, op: Op) {
    // The undo is the window's; nothing here takes it back.
    mail_core::act::perform(
        store,
        mail_domain::On::Conversation(thread),
        op,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
}

/// The first account's Travel label on its first conversation, and a second account, an IMAP
/// one whose folders have been listed, with a Work label on its inbox conversation and a
/// conversation in Projects.
async fn two_accounts(store: &Store) {
    let travel = seed::label(store, &account(), TRAVEL).await;
    act(
        store,
        thread_called(store, super::window::INBOX[0].1).await,
        Op::Label(travel, Membership::In),
    )
    .await;

    let manual = mail_domain::presets::Manual {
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
    let preset = mail_domain::presets::manual(YOU, &manual, jiff::Timestamp::now());
    seed::add_planned(store, &other(), &preset.plan, Some(&preset.expected_caps)).await;
    seed::add_identity(store, &other(), YOU, IsDefault::Default).await;
    seed::folders(store, &other(), &["INBOX", PROJECTS]).await;
    deliver_to(store, other(), "INBOX", 1, "The quarterly plan").await;
    deliver_to(store, other(), PROJECTS, 1, "The project brief").await;
    let work = seed::label(store, &other(), WORK).await;
    act(
        store,
        thread_called(store, "The quarterly plan").await,
        Op::Label(work, Membership::In),
    )
    .await;
}

/// The window over [`two_accounts`], with a Space of both and a Space of the first alone.
async fn opened() -> Window {
    Window::open_with(jiff::Timestamp::now(), two_accounts, |dir, contexts| {
        let look = ui_components::prelude::SpaceLook::default();
        let spaces = space::built(
            vec![
                (
                    "Both".to_owned(),
                    look.clone(),
                    Mail::of(vec![account(), other()]),
                ),
                ("Mine".to_owned(), look, Mail::of(vec![account()])),
            ],
            0,
        );
        let dirs = WindowDirs {
            config: dir.join("config"),
            state: dir.join("state"),
        };
        space::save(Some(&dirs), &spaces).expect("the Spaces are written");
        contexts
    })
    .await
}

/// How the sidebar draws one label or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Drawn {
    Not,
    Plain,
    Badged(String),
}

/// What the sidebar draws of each label and folder this lane knows: Labels, then Folders.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Side {
    labels: Vec<(&'static str, Drawn)>,
    folders: Vec<(&'static str, Drawn)>,
}

/// How `name` is drawn in the list called `list`.
fn drawn(h: &Harness, list: &str, name: &str) -> Drawn {
    let row = format!("[aria-label=\"{list}\"] .ds-row[data-place=\"{name}\"]");
    if h.count(&row) == 0 {
        return Drawn::Not;
    }
    // A place's count is its row's; a folder's is a badge of the UI kit's beside its name.
    let count = h
        .text_of(&format!("{row} .ds-row-count"))
        .or_else(|| h.text_of(&format!("{row} .ds-badge")));
    match count {
        Some(count) => Drawn::Badged(count.trim().to_owned()),
        None => Drawn::Plain,
    }
}

/// How many counts the sidebar draws, on places and folders.
fn badges(h: &Harness) -> usize {
    h.count(".side .ds-row-count") + h.count(".side .ds-badge")
}

/// Wait for every badge of the sidebar to go: the places' counts (the Inbox, the Spaces) are
/// read apart from the labels' and folders' that [`draws_for`] waits for, so they follow them.
fn no_badge_is_left(window: &mut Window) {
    window.until("a badge is left", |h| badges(h) == 0);
}

/// What the sidebar draws now.
fn seen(h: &Harness) -> Side {
    Side {
        labels: [TRAVEL, WORK]
            .map(|name| (name, drawn(h, copy::aria::PLACES, name)))
            .to_vec(),
        folders: vec![(PROJECTS, drawn(h, copy::aria::FOLDERS, PROJECTS))],
    }
}

/// What the store says the sidebar should draw for `scope`: each label and folder of the
/// accounts in it, badged with its unread conversations in those accounts.
async fn expected(client: &Client, scope: &[AccountId]) -> Side {
    let now = jiff::Timestamp::now();
    let stored = client.stored();
    let accounts = Scope::Accounts(scope.to_vec());
    let unread = async |place: Filter| {
        let n = stored
            .count(
                &accounts,
                &Filter::And(vec![place, Filter::Read(ReadState::Unread)]),
                now,
            )
            .await
            .expect("a count");
        if n == 0 {
            Drawn::Plain
        } else {
            Drawn::Badged(n.to_string())
        }
    };
    let label = async |name: &'static str| {
        let mut found = None;
        for account in scope {
            found = stored
                .labels(account.clone())
                .await
                .expect("the labels")
                .into_iter()
                .find(|label| label.name == name);
            if found.is_some() {
                break;
            }
        }
        let drawn = match found {
            Some(label) => unread(Filter::HasLabel(label.id)).await,
            None => Drawn::Not,
        };
        (name, drawn)
    };
    let held = scope.contains(&other())
        && stored
            .folders(other())
            .await
            .expect("the folders")
            .iter()
            .any(|folder| folder.path == PROJECTS);
    let projects = if held {
        unread(Filter::InFolder(MailboxRef {
            account: other(),
            path: PROJECTS.to_owned(),
        }))
        .await
    } else {
        Drawn::Not
    };
    Side {
        labels: vec![label(TRAVEL).await, label(WORK).await],
        folders: vec![(PROJECTS, projects)],
    }
}

/// Wait for the sidebar to draw what the store says for `scope`, and say what it drew if not.
async fn draws_for(window: &mut Window, what: &str, scope: &[AccountId]) -> Side {
    let want = expected(&window.client, scope).await;
    let deadline = std::time::Instant::now() + crate::settle::WAIT_BOUND;
    while std::time::Instant::now() < deadline && seen(&window.harness) != want {
        window.harness.advance(ms(10));
        tokio::time::sleep(ms(1)).await;
    }
    assert_eq!(seen(&window.harness), want, "{what}");
    want
}

/// The tile of the account at `address`.
fn tile(address: &str) -> String {
    format!(
        "[role=\"group\"][aria-label=\"{}\"] [aria-label^=\"{address}\"]",
        copy::aria::ACCOUNTS_IN_SPACE
    )
}

/// Take the account at `address` out of the Space, from its tile's menu.
fn take_out(window: &mut Window, address: &str) {
    let at = window.centre(&tile(address));
    window
        .harness
        .press(at, ui_components::base::press::PointerButton::Secondary);
    menu_item(&mut window.harness, copy::menus::REMOVE_FROM_SPACE);
    window.until("the menu goes", |h| h.count(".ds-menu") == 0);
}

/// A connection of the store's own, as `mailo` in a terminal opens.
async fn terminal(window: &Window) -> Store {
    window.second_connection().await
}

#[test]
fn accounts_removed_from_the_space_take_their_labels_folders_and_badges() {
    crate::lane(async move {
        let mut window = opened().await;
        let both = draws_for(
            &mut window,
            "both accounts' labels and folder",
            &[account(), other()],
        )
        .await;
        assert_eq!(
            both.labels,
            [
                (TRAVEL, Drawn::Badged("1".to_owned())),
                (WORK, Drawn::Badged("1".to_owned()))
            ],
            "the seed is not what this lane means"
        );
        assert_eq!(both.folders, [(PROJECTS, Drawn::Badged("1".to_owned()))]);

        take_out(&mut window, ME);
        draws_for(&mut window, "only the second account's", &[other()]).await;
        take_out(&mut window, YOU);
        let none = draws_for(&mut window, "nothing, with no account in the Space", &[]).await;
        assert!(
            none.labels.iter().all(|(_, drawn)| *drawn == Drawn::Not),
            "{none:?}"
        );
        no_badge_is_left(&mut window);
    });
}

#[test]
fn accounts_removed_from_the_app_take_their_labels_folders_and_badges() {
    crate::lane(async move {
        let mut window = opened().await;
        draws_for(
            &mut window,
            "both accounts' labels and folder",
            &[account(), other()],
        )
        .await;

        let terminal = terminal(&window).await;
        mail_core::account::remove(&terminal, &mail_core::Vault::in_memory(), other())
            .await
            .expect("the account was there");
        assert!(
            window
                .client
                .stored()
                .labels(other())
                .await
                .expect("the labels")
                .is_empty(),
            "the removed account's labels stayed in the store"
        );
        draws_for(&mut window, "only the first account's", &[account()]).await;

        mail_core::account::remove(&terminal, &mail_core::Vault::in_memory(), account())
            .await
            .expect("the account was there");
        draws_for(&mut window, "nothing, with no account left", &[]).await;
        no_badge_is_left(&mut window);
    });
}

#[test]
fn pressing_a_tile_or_another_space_draws_that_scope_alone() {
    crate::lane(async move {
        let mut window = opened().await;
        draws_for(&mut window, "both accounts'", &[account(), other()]).await;

        window.click(&tile(ME));
        draws_for(&mut window, "the first account's tile", &[account()]).await;
        window.click(&tile(YOU));
        draws_for(&mut window, "the second account's tile", &[other()]).await;

        window.click(".ds-spaces-dot-hold:nth-child(2)");
        window.harness.advance(ms(100));
        draws_for(&mut window, "the Space of the first account", &[account()]).await;
        window.click(".ds-spaces-dot-hold:nth-child(1)");
        draws_for(&mut window, "both again", &[account(), other()]).await;
    });
}

#[test]
fn drafts_and_what_is_left_on_the_server_are_the_accounts_shown() {
    crate::lane(async move {
        let mut window = opened().await;
        let store = terminal(&window).await;
        for (of, count) in [(account(), 2), (other(), 1)] {
            let copies: Vec<RemoteRef> = (0..count)
                .map(|n| RemoteRef::Graph {
                    mailbox: "Drafts".to_owned(),
                    id: format!("draft-{n}"),
                })
                .collect();
            seed::left_on_the_server(&store, &of, &copies, &seed::Waits::Nothing).await;
            seed::put_draft(&store, &of, "unsent").await;
        }
        window.click("[data-place=\"Drafts\"]");
        let shows = |window: &mut Window, what: &str, drafts: usize, left: u64| {
            let mark = format!("[data-server-only=\"{left}\"]");
            window.until(&format!("the drafts of {what}"), |h| {
                h.count(".list .ds-list-item") == drafts && h.count(&mark) == 1
            });
        };
        shows(&mut window, "both", 2, 3);
        // Neither the mark nor a tile writes what it stands for: resting on it says it.
        for (on, tip) in [
            (
                "[data-server-only]".to_owned(),
                copy::status::drafts_on_server_only(3),
            ),
            (tile(YOU), YOU.to_owned()),
            (tile(ME), ME.to_owned()),
        ] {
            use super::drive::Drive as _;
            let at = window.centre(&on);
            window.harness.pointer_move(at);
            window.until(&format!("the tooltip of {on}"), |h| {
                h.text_of(".ds-tooltip").as_deref() == Some(tip.as_str())
            });
        }
        window.click(&tile(ME));
        shows(&mut window, "the first account", 1, 2);
        window.click(&tile(YOU));
        shows(&mut window, "the second account", 1, 1);

        window.click(".ds-spaces-dot-hold:nth-child(2)");
        window.harness.advance(ms(100));
        window.click("[data-place=\"Drafts\"]");
        shows(&mut window, "the Space of the first alone", 1, 2);
    });
}

/// Every way of asking for mail holds to the accounts it is asked of: a list, a search, a count,
/// one read at once, and what an export takes.
#[test]
fn every_list_count_search_and_export_is_of_the_accounts_asked() {
    use mail_core::client::export::What;
    use mail_core::client::query::{Conversations, Counts, Search, Which};
    crate::lane(async move {
        let window = opened().await;
        let client = &window.client;
        let now = jiff::Timestamp::now();
        let everything = Query {
            filter: Filter::All,
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq {
                after: None,
                limit: 100,
            },
        };
        let store = terminal(&window).await;
        let (mine, theirs) = (
            threads_of(&store, account()).await,
            threads_of(&store, other()).await,
        );
        assert!(!mine.is_empty() && theirs.len() == 2, "the seed");
        let both: Vec<ThreadId> = mine.iter().chain(&theirs).copied().collect();
        let sorted = |mut ids: Vec<ThreadId>| {
            ids.sort();
            ids.dedup();
            ids
        };
        for (scope, want) in [
            (Scope::All, both.clone()),
            (Scope::Accounts(vec![account(), other()]), both),
            (Scope::Accounts(vec![account()]), mine),
            (Scope::Accounts(vec![other()]), theirs),
            (Scope::Accounts(Vec::new()), Vec::new()),
        ] {
            let want = sorted(want);
            let found = async |which: Which| {
                let scope = scope.clone();
                let found = client.read(Conversations { scope, which }).await;
                sorted(
                    found
                        .expect("a list")
                        .threads
                        .iter()
                        .map(|t| t.id)
                        .collect(),
                )
            };
            assert_eq!(
                found(Which::Matching(everything.clone())).await,
                want,
                "{scope:?}"
            );
            assert_eq!(
                found(Which::Singles(everything.clone())).await,
                want,
                "{scope:?}"
            );
            let search = Search {
                input: "is:unread".to_owned(),
                labels: Vec::new(),
                accounts: Vec::new(),
                within: None,
                order: mail_logic::search::Order::default(),
                limit: 100,
            };
            let unread = client
                .stored()
                .threads(
                    &scope,
                    &Query {
                        filter: Filter::Read(ReadState::Unread),
                        ..everything.clone()
                    },
                    now,
                )
                .await
                .expect("a page");
            let unread = sorted(unread.items.iter().map(|t| t.id).collect());
            assert!(unread.iter().all(|id| want.contains(id)), "{scope:?}");
            assert_eq!(found(Which::Searched(search)).await, unread, "{scope:?}");

            let total = u64::try_from(want.len()).expect("a count");
            let asked = (scope.clone(), Filter::All);
            let counted = client
                .read(Counts(vec![asked.clone()]))
                .await
                .expect("counts");
            assert_eq!(Counts::of(&counted, &asked), Some(total), "{scope:?}");
            let stored = client.stored();
            assert_eq!(
                stored
                    .count(&scope, &Filter::All, now)
                    .await
                    .expect("a count"),
                total,
                "{scope:?}"
            );

            let taken = client
                .export()
                .select(&scope, &What::Words("all".to_owned()), now)
                .await
                .expect("an export");
            let mut of = Vec::new();
            for id in taken {
                of.push(stored.message(id).await.expect("the message").thread);
            }
            assert_eq!(sorted(of), want, "{scope:?}");
        }

        // A folder is exported as the folder, which no words name.
        let folder = What::Listed(Filter::InFolder(MailboxRef {
            account: other(),
            path: PROJECTS.to_owned(),
        }));
        for (scope, count) in [(vec![other()], 1), (vec![account()], 0)] {
            let taken = client
                .export()
                .select(&Scope::Accounts(scope), &folder, now)
                .await
                .expect("an export");
            assert_eq!(taken.len(), count);
        }
    });
}

/// Every conversation of both accounts'.
async fn every(store: &Store) -> Vec<ThreadId> {
    let mut every = threads_of(store, account()).await;
    every.extend(threads_of(store, other()).await);
    every
}

#[test]
fn reading_then_deleting_every_message_clears_every_badge_and_keeps_the_labels() {
    crate::lane(async move {
        let mut window = opened().await;
        draws_for(&mut window, "both accounts'", &[account(), other()]).await;

        let terminal = terminal(&window).await;
        for thread in every(&terminal).await {
            act(&terminal, thread, Op::SetRead(ReadState::Read)).await;
        }
        let read = draws_for(
            &mut window,
            "every badge gone once read",
            &[account(), other()],
        )
        .await;
        // Labels the person or the server made stay with no mail, as Gmail keeps them.
        assert_eq!(read.labels, [(TRAVEL, Drawn::Plain), (WORK, Drawn::Plain)]);
        assert_eq!(read.folders, [(PROJECTS, Drawn::Plain)]);

        for thread in every(&terminal).await {
            act(&terminal, thread, Op::Trash).await;
        }
        let deleted = draws_for(
            &mut window,
            "still none once deleted",
            &[account(), other()],
        )
        .await;
        assert_eq!(deleted, read);
        no_badge_is_left(&mut window);
    });
}

#[test]
#[ignore = "gap: a label's list and badge count its conversations in Trash; leaving them out \
            is per conversation, and a conversation is in Trash when any message of it is"]
fn deleting_unread_mail_takes_its_labels_badges() {
    crate::lane(async move {
        let mut window = opened().await;
        draws_for(&mut window, "both accounts'", &[account(), other()]).await;

        let terminal = terminal(&window).await;
        for thread in every(&terminal).await {
            act(&terminal, thread, Op::Trash).await;
        }
        window.until("no label badged once its mail is deleted", |h| {
            seen(h).labels == [(TRAVEL, Drawn::Plain), (WORK, Drawn::Plain)]
        });
    });
}

/// Start a new message, see that it is from `address`, and put it away.
fn writes_from(window: &mut Window, what: &str, address: &str) {
    window.press(&[PRIMARY], Key::Char('n'), 1);
    window.until(&format!("{what}: a new message"), |h| {
        h.count(".cpage .c-body") == 1
    });
    window.until(&format!("{what}: from {address}"), |h| {
        h.text_of(".cpage")
            .is_some_and(|page| page.contains(address))
    });
    window.press(&[], Key::Escape, 1);
    window.until("Esc closes it", |h| h.count(".cpage") == 0);
}

#[test]
fn a_new_message_is_from_the_account_looked_at_or_the_one_chosen() {
    crate::lane(async move {
        let mut window = opened().await;
        writes_from(&mut window, "the Inbox of both", ME);
        for (list, place) in [(copy::aria::PLACES, WORK), (copy::aria::FOLDERS, PROJECTS)] {
            let row = format!("[aria-label=\"{list}\"] .ds-row[data-place=\"{place}\"]");
            window.click(&row);
            writes_from(&mut window, place, YOU);
        }
        window.click(&format!(
            "[aria-label=\"{}\"] .ds-row[data-place=\"{TRAVEL}\"]",
            copy::aria::PLACES
        ));
        writes_from(&mut window, TRAVEL, ME);

        let popup = format!(
            ".ds-popup button[aria-label=\"{}\"]",
            copy::fields::SEND_FROM
        );
        let config = mail_ui_model::settings::SettingsFile::in_dir(&window.dirs().config);
        let pick = |window: &mut Window, name: &'static str| {
            window.in_settings(copy::titles::COMPOSING, |settings| {
                super::hands::click(settings, &popup);
                menu_item(settings, name);
                super::hands::until(settings, "the choice is shown", |h| {
                    h.text_of(&popup).is_some_and(|text| text.contains(name))
                });
            });
        };
        pick(&mut window, YOU);
        assert_eq!(
            mail_ui_model::settings::load(&config).compose.send_from,
            YOU
        );
        writes_from(&mut window, "chosen", YOU);

        pick(&mut window, copy::fields::AUTOMATIC);
        assert_eq!(mail_ui_model::settings::load(&config).compose.send_from, "");
        writes_from(&mut window, "Automatic again", ME);
    });
}
