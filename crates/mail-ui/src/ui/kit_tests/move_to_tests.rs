//! "Move to…" in the running window: the menu offers the account's own folders and nothing
//! else, a pick files the conversation through `Op::File` with the undo every op has, and a row
//! dropped on a folder in the sidebar is filed the same way.

use crate::ui::fixtures::{kept_blob, settle_quiet, settle_until_read};
use std::sync::Arc;

use dioxus::core::VirtualDom;
use dioxus::html::input_data::keyboard_types::Modifiers;
use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;

use crate::ui::fixtures::{
    FakePointer, INSIDE_THE_SHELL, Seen, chord, click, dispatching, empty, listed_subjects,
    menu_names, open_row_menu, pick_named, pointer, put_folders, rebuild_settled, row_named,
};
use mail_ui_kit::fetching::folder_open::Fetcher;
use mail_ui_kit::move_to::{destinations, folder_label, items};
use mail_ui_kit::view::folder_filter;

fn acct_imap() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000d1"))
}
const FROM: &str = "Projects/2026";
const TO: &str = "Projects";

fn folder(path: &str, special: Option<SpecialUse>, holds: Holds) -> Folder {
    Folder {
        account: acct_imap(),
        path: path.to_owned(),
        delimiter: Some('/'),
        special,
        subscription: Subscription::Subscribed,
        holds,
    }
}

/// A non-Gmail acct_imap() account with folders of its own, special-use ones, a level that holds only
/// folders, a label of the user's, and two conversations in `FROM`.
async fn store() -> (Arc<Store>, tempfile::TempDir, Vec<ThreadId>) {
    let (store, dir) = empty().await;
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
    let preset = presets::manual("me@nowhere.example", &manual, jiff::Timestamp::now());
    // As a first sync finds a server that files: its Archive folder is named, so a move to a
    // folder is something the server is told.
    let caps = AccountCaps {
        archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
        ..preset.expected_caps.clone()
    };
    seed::add_planned(&store, &acct_imap(), &preset.plan, Some(&caps)).await;
    put_folders(
        &store,
        &acct_imap(),
        vec![
            folder("INBOX", None, Holds::Mail),
            folder("Sent", Some(SpecialUse::Sent), Holds::Mail),
            folder("Trash", Some(SpecialUse::Trash), Holds::Mail),
            folder("Lists", None, Holds::FoldersOnly),
            folder(TO, None, Holds::Mail),
            folder(FROM, None, Holds::Mail),
            folder("收據", None, Holds::Mail),
        ],
    )
    .await;
    seed::label(&store, &acct_imap(), "travel").await;
    let mut threads = Vec::new();
    for (uid, subject) in [(1, "Q3 plan draft"), (2, "Budget for the Q3 plan")] {
        threads.push(deliver(&store, uid, subject).await);
    }
    (store, dir, threads)
}

/// One unread message the server holds in `FROM`.
async fn deliver(store: &Store, uid: u32, subject: &str) -> ThreadId {
    let raw = kept_blob(store, b"x").await;
    let thread = ThreadId::generate();
    let message = Message {
        id: MessageId::generate(),
        thread,
        account: acct_imap(),
        key: MessageKey::Rfc(
            mail_domain::RfcMessageId::parse(&format!("m{uid}@example.test")).unwrap(),
        ),
        date: jiff::Timestamp::now() - jiff::SignedDuration::from_hours(i64::from(uid)),
        from: Some(Address {
            name: None,
            email: "someone@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: subject.to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: None,
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: FolderRoles::default().filed_as(FROM),
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    let ingest = Ingest {
        mailbox: MailboxRef {
            account: acct_imap(),
            path: FROM.to_owned(),
        },
        validity: UidValidity::Same,
        cursor: None,
        messages: vec![Fetched {
            remote: RemoteRef::Imap {
                mailbox: FROM.to_owned(),
                uidvalidity: 1,
                uid,
            },
            key: message.key.clone(),
            raw,
            message,
        }],
        flags: vec![],
        flag_colors: Vec::new(),
        reply_marks: Vec::new(),
        labels: vec![],
        label_names: Vec::new(),
        provider_threads: Vec::new(),
        gone: vec![],
    };
    mail_core::client::testing::core::write::ingest(
        store,
        &acct_imap(),
        ingest,
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    thread
}

/// How many conversations the folder at `path` lists: its own place's filter, asked of the store.
async fn in_folder(store: &Arc<Store>, path: &str) -> u64 {
    let place = folder_filter(&MailboxRef {
        account: acct_imap(),
        path: path.to_owned(),
    });
    crate::ui::fixtures::client(store)
        .stored()
        .count(
            &mail_ui_kit::space::Scope::All,
            &place,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
}

/// How many conversations carry the label a move into `path` files under.
async fn filed_in(store: &Arc<Store>, path: &str) -> u64 {
    let client = crate::ui::fixtures::client(store);
    let label = folder_label(&client, acct_imap(), path).await.unwrap();
    client
        .stored()
        .count(
            &mail_ui_kit::space::Scope::All,
            &Filter::HasLabel(label),
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
}

/// Filing moves still waiting for the server.
async fn queued_moves(store: &Store) -> usize {
    seed::outbox_ops(store, &acct_imap())
        .await
        .iter()
        .filter(|op| matches!(op, ProtoOp::File { .. }))
        .count()
}

#[tokio::test]
async fn the_menu_offers_the_accounts_own_folders_and_nothing_else() {
    let (store, _dir, _) = store().await;
    let offered: Vec<String> = destinations(&crate::ui::fixtures::client(&store), acct_imap())
        .await
        .into_iter()
        .map(|d| d.path)
        .collect();
    assert_eq!(offered, [TO, FROM, "收據"]);
    let keys: Vec<String> =
        items(&destinations(&crate::ui::fixtures::client(&store), acct_imap()).await)
            .into_iter()
            .map(|item| item.key)
            .collect();
    assert_eq!(keys, offered);
    // A POP3-like account, with no listing at all, has nothing to offer.
    let (bare, _dir) = crate::ui::fixtures::seeded().await;
    assert!(
        destinations(
            &crate::ui::fixtures::client(&bare),
            crate::ui::fixtures::acct_account()
        )
        .await
        .is_empty()
    );
}

async fn window(store: Arc<Store>) -> (VirtualDom, Seen) {
    dispatching();
    let fetcher = Fetcher(Arc::new(|_, account, _, _| {
        Box::pin(async move {
            Ok(
                mail_core::client::testing::core::sync::report::PassEnd::Finished(
                    mail_core::client::testing::core::sync::report::AccountReport {
                        account,
                        address: "me@nowhere.example".to_owned(),
                        counts: mail_core::client::testing::core::sync::report::Counts::default(),
                        trouble: Vec::new(),
                    },
                ),
            )
        })
    }));
    let mut dom = VirtualDom::new(crate::ui::app::App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(fetcher);
    let seen = rebuild_settled(&mut dom).await;
    (dom, seen)
}

/// Open `FROM`'s place, and return what the list drew.
async fn open_the_folder(dom: &mut VirtualDom, seen: &Seen) -> Seen {
    let drawn = click(dom, seen.folder(FROM));
    drawn.merge(crate::ui::fixtures::settle_quiet_seen(dom).await)
}

#[tokio::test]
async fn moving_to_a_folder_files_it_there_and_undo_brings_it_back() {
    let (store, _dir, _) = store().await;
    let (mut dom, seen) = window(store.clone()).await;
    let listed = open_the_folder(&mut dom, &seen).await;
    let (from_before, to_before) = (in_folder(&store, FROM).await, filed_in(&store, TO).await);
    assert_eq!((from_before, to_before), (2, 0));

    let subjects = listed_subjects(&dioxus_ssr::render(&dom));
    assert_eq!(subjects.len(), 2, "the folder lists both conversations");
    let opened = open_row_menu(&mut dom, &listed, &subjects[0]);
    assert!(
        menu_names(&dioxus_ssr::render(&dom))
            .contains(&mail_ui_model::copy::menus::MOVE_TO.to_owned()),
        "the row's menu offers no Move to…"
    );
    let picked = pick_named(&mut dom, &opened, mail_ui_model::copy::menus::MOVE_TO).await;
    let menu = floated(&mut dom, picked).await;
    let page = dioxus_ssr::render(&dom);
    // the UI kit's pick list floats where the row's menu stood, in the root's overlay, not in the row.
    let drawn = &page[page
        .find("class=\"ds-pick-list")
        .expect("the picker did not open")..];
    for path in [TO, FROM, "收據"] {
        assert!(
            drawn.contains(&format!(">{path}</b>")),
            "{path} is not offered"
        );
    }
    for not in ["INBOX", "Sent", "Trash", "Lists", "travel"] {
        assert!(
            !drawn.contains(&format!(">{not}</b>")),
            "{not} is offered: {drawn}"
        );
    }

    // The first folder is the list's selection; Enter takes it.
    chord(
        &mut dom,
        "Enter",
        Modifiers::empty(),
        // The list and its field are both named "Move to"; the keys go to the field.
        *menu.all("aria-label", "Move to").last().expect("the field"),
    );
    // The move is a chain of store calls the window waits on, which a quiet spell does not span.
    settle_until_read(
        &mut dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        async |dom| {
            in_folder(&store, FROM).await == from_before - 1
                && dioxus_ssr::render(dom).contains("Moved to folder")
        },
    )
    .await;
    assert_eq!(
        in_folder(&store, FROM).await,
        from_before - 1,
        "it is still listed in {FROM}"
    );
    assert_eq!(
        filed_in(&store, TO).await,
        to_before + 1,
        "it was not filed in {TO}"
    );
    assert_eq!(
        queued_moves(&store).await,
        1,
        "the server was not asked to move it"
    );
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("Moved to folder"), "no toast: {page}");

    // ⌘Z: back where it was, and the server never hears of it.
    chord(
        &mut dom,
        "z",
        crate::ui::fixtures::PRIMARY,
        dioxus::core::ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    settle_until_read(
        &mut dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        async |_| in_folder(&store, FROM).await == from_before,
    )
    .await;
    assert_eq!(
        in_folder(&store, FROM).await,
        from_before,
        "undo did not bring it back"
    );
    assert_eq!(filed_in(&store, TO).await, to_before);
    assert_eq!(
        queued_moves(&store).await,
        0,
        "the move is still queued after its undo"
    );
}

/// Draw until the menu a click opened has floated into the root's overlay: the UI kit's menu is
/// placed a frame after it is asked for.
async fn floated(dom: &mut VirtualDom, mut drawn: Seen) -> Seen {
    for _ in 0..8 {
        if drawn.get("aria-label", "Move to").is_some()
            || tokio::time::timeout(std::time::Duration::from_millis(100), dom.wait_for_work())
                .await
                .is_err()
        {
            break;
        }
        let mut more = Seen::default();
        dom.render_immediate(&mut more);
        drawn = drawn.merge(more);
    }
    drawn
}

/// The folders of the moves still waiting for the server, oldest first.
async fn queued_folders(store: &Store) -> Vec<String> {
    seed::outbox_ops(store, &acct_imap())
        .await
        .into_iter()
        .filter_map(|op| match op {
            ProtoOp::File { folder, .. } => Some(folder),
            _ => None,
        })
        .collect()
}

/// Filed into `path`, as a pick in the menu does it, with the undo it hands the toast.
async fn file(store: &Arc<Store>, thread: ThreadId, path: &str) -> mail_logic::undo::Undo {
    let label = folder_label(&crate::ui::fixtures::client(store), acct_imap(), path)
        .await
        .unwrap();
    mail_core::client::testing::core::act::perform(
        store,
        mail_domain::On::Conversation(thread),
        Op::File(label),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .expect("the move was not made")
}

#[tokio::test]
async fn a_move_taken_back_with_nothing_after_it_never_reaches_the_server() {
    let (store, _dir, threads) = store().await;
    let moved = file(&store, threads[0], TO).await;
    // Another conversation's move, queued later, is not this one's business.
    file(&store, threads[1], "收據").await;
    assert_eq!(queued_folders(&store).await, [TO, "收據"]);

    assert!(
        mail_core::client::testing::core::act::take_back(&store, &moved)
            .await
            .is_ok()
    );
    assert_eq!(
        queued_folders(&store).await,
        ["收據"],
        "the move is still queued"
    );
    assert_eq!(filed_in(&store, TO).await, 0);
}

#[tokio::test]
async fn a_move_with_a_later_one_on_the_same_conversation_stays_queued_when_taken_back() {
    let (store, _dir, threads) = store().await;
    let first = file(&store, threads[0], TO).await;
    file(&store, threads[0], "收據").await;
    assert_eq!(queued_folders(&store).await, [TO, "收據"]);

    assert!(
        mail_core::client::testing::core::act::take_back(&store, &first)
            .await
            .is_ok()
    );
    // Withdrawing the first would write the state from before it under the second, which was
    // made on top of it. Both go, in the order they were made, and the second is where it ends.
    assert_eq!(
        queued_folders(&store).await,
        [TO, "收據"],
        "a move with a later one on the same messages was withdrawn"
    );
    assert_eq!(
        filed_in(&store, "收據").await,
        1,
        "the later move was undone"
    );
    assert_eq!(
        filed_in(&store, TO).await,
        0,
        "the undo did not take the first back"
    );
    assert_eq!(
        in_folder(&store, FROM).await,
        1,
        "the later move left it in {FROM}"
    );
}

#[tokio::test]
async fn a_row_dropped_on_a_folder_is_filed_there() {
    let (store, _dir, _) = store().await;
    let (mut dom, seen) = window(store.clone()).await;
    let listed = open_the_folder(&mut dom, &seen).await;
    let (from_before, to_before) = (
        in_folder(&store, "收據").await,
        filed_in(&store, "收據").await,
    );
    let moving_before = in_folder(&store, FROM).await;
    let at = |x: f64, y: f64, held: bool| FakePointer {
        client: (x, y),
        offset: (4.0, 4.0),
        held,
    };
    let row = row_named(&listed, &listed_subjects(&dioxus_ssr::render(&dom))[0]);
    let target = seen.folder("收據");
    pointer(&mut dom, "pointerdown", row, at(420.0, 120.0, true));
    pointer(&mut dom, "pointermove", row, at(300.0, 160.0, true));
    // The drag goes live once the conversation it carries is read.
    settle_quiet(&mut dom).await;
    pointer(&mut dom, "pointermove", row, at(120.0, 300.0, true));
    let lit = dioxus_ssr::render(&dom);
    assert!(folder_accepts(&lit), "no folder offers to take it: {lit}");
    pointer(&mut dom, "pointerenter", target, at(120.0, 300.0, true));
    pointer(&mut dom, "pointerup", target, at(120.0, 300.0, false));
    settle_until_read(
        &mut dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        async |_| in_folder(&store, FROM).await == moving_before - 1,
    )
    .await;

    assert_eq!(
        in_folder(&store, FROM).await,
        moving_before - 1,
        "it is still in {FROM}"
    );
    assert_eq!(
        filed_in(&store, "收據").await,
        to_before + 1,
        "it was not filed"
    );
    // It is listed there at once, before the server has moved it.
    assert_eq!(in_folder(&store, "收據").await, from_before + 1);
    let page = dioxus_ssr::render(&dom);
    assert!(!folder_accepts(&page), "the drag outlived the drop: {page}");
}

/// Whether a folder's row (the UI kit's `Row`, carrying `data-place`) is drawn as taking the row
/// being dragged.
fn folder_accepts(page: &str) -> bool {
    // Tags alone: the page carries the stylesheet too, whose rules name the same attributes.
    page.split('<')
        .filter_map(|element| element.split('>').next())
        .any(|tag| tag.contains("data-drop=\"accepts\"") && tag.contains("data-place=\""))
}
