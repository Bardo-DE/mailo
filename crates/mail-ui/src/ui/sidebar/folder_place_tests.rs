//! A server folder as a place, in the running window: choosing its row lists what the server
//! holds there and fetches it once, its badge counts it, and an op keeps or lets go of a row by
//! the folders its messages are in.

use super::super::app::App;
use super::folder_tests::{acct_imap, folder};
use crate::ui::fixtures::settle_quiet;
use crate::ui::fixtures::{
    Seen, click, dispatching, empty, kept_blob, put_folders, rebuild_settled,
};
use dioxus::core::{NoOpMutations, VirtualDom};
use dioxus::prelude::*;
use mail_core::client::testing::core::fetch::FolderFetch;
use mail_core::client::testing::core::sync::report::{AccountReport, Counts, PassEnd};
use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::*;
use mail_ui_kit::fetching::folder_open::Fetcher;
use mail_ui_kit::motion::belongs;
use mail_ui_kit::view::{Shell, folder_of, places_with};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const PROJECTS: &str = "Projects/2026";
const RECEIPTS: &str = "收據";
const OLD: &str = "Old news";

/// A non-Gmail acct_imap() account with nested folders, one of them unfollowed, and mail in three.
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
    assert_ne!(preset.expected_caps.labels, ServerLabels::Supported);
    seed::add_planned(
        &store,
        &acct_imap(),
        &preset.plan,
        Some(&preset.expected_caps),
    )
    .await;
    let mut old = folder(OLD, Some('/'));
    old.subscription = Subscription::Unsubscribed;
    put_folders(
        &store,
        &acct_imap(),
        vec![
            folder("INBOX", Some('/')),
            folder("Projects", Some('/')),
            folder(PROJECTS, Some('/')),
            folder(RECEIPTS, Some('/')),
            old,
        ],
    )
    .await;
    let mut threads = Vec::new();
    for (path, uid, subject) in [
        (PROJECTS, 1, "Q3 plan draft"),
        (PROJECTS, 2, "Budget for the Q3 plan"),
        (RECEIPTS, 3, "Your receipt for September"),
        (OLD, 4, "A newsletter from last year"),
    ] {
        threads.push(deliver(&store, acct_imap(), path, uid, subject).await);
    }
    (store, dir, threads)
}

fn remote(path: &str, uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: path.to_owned(),
        uidvalidity: 1,
        uid,
    }
}

fn batch(account: AccountId, path: &str) -> Ingest {
    Ingest {
        mailbox: MailboxRef {
            account,
            path: path.to_owned(),
        },
        validity: UidValidity::Same,
        cursor: None,
        messages: vec![],
        flags: vec![],
        flag_colors: Vec::new(),
        reply_marks: Vec::new(),
        labels: vec![],
        label_names: Vec::new(),
        provider_threads: Vec::new(),
        gone: vec![],
    }
}

/// One unread message the server holds in `path`, filed as a header fetch from there files it.
async fn deliver(
    store: &Store,
    account: AccountId,
    path: &str,
    uid: u32,
    subject: &str,
) -> ThreadId {
    let raw = kept_blob(store, b"x").await;
    let thread = ThreadId::generate();
    let message = Message {
        id: MessageId::generate(),
        thread,
        account: account.clone(),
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
        mailbox: FolderRoles::default().filed_as(path),
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    let mut ingest = batch(account.clone(), path);
    ingest.messages.push(Fetched {
        remote: remote(path, uid),
        key: message.key.clone(),
        raw,
        message,
    });
    mail_core::client::testing::core::write::ingest(
        store,
        &account,
        ingest,
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    thread
}

/// A fetcher that counts what it is asked for and answers `answer`.
fn counting(answer: Result<(), &'static str>) -> (Fetcher, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let fetcher = Fetcher(Arc::new(move |_store, account, path: String, _now| {
        assert!(
            [PROJECTS, RECEIPTS, OLD, "Projects"].contains(&path.as_str()),
            "{path}"
        );
        seen.fetch_add(1, Ordering::SeqCst);
        let end = answer
            .map(|()| {
                PassEnd::Finished(AccountReport {
                    account,
                    address: "me@nowhere.example".to_owned(),
                    counts: Counts::default(),
                    trouble: Vec::new(),
                })
            })
            .map_err(str::to_owned);
        Box::pin(async move { end })
    }));
    (fetcher, calls)
}

async fn window(store: Arc<Store>, fetcher: Fetcher) -> (VirtualDom, Seen) {
    dispatching();
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(fetcher);
    let seen = rebuild_settled(&mut dom).await;
    (dom, seen)
}

/// Where the on-demand fetch of `path` on the account stands, as the window's fetching has it.
fn folder_state(dom: &mut VirtualDom, path: &str) -> FolderFetch {
    dom.in_scope(crate::ui::fixtures::opened(), || {
        consume_context::<mail_ui_kit::fetching::Fetching>().folder(acct_imap(), path)
    })
}

/// The folder row whose path is `path`: from the row that names it to the next row.
fn row<'a>(page: &'a str, path: &str, _name: &str) -> &'a str {
    let start = page
        .find(&format!("data-place=\"{path}\""))
        .unwrap_or_else(|| panic!("no row for {path}: {page}"));
    let tail = &page[start + 1..];
    let end = tail
        .find("data-place=\"")
        .map_or(page.len(), |at| start + 1 + at);
    &page[start..end]
}

/// The count a row's badge shows: the UI kit's row count, as a place's row has it.
fn count(row: &str) -> Option<&str> {
    const LABEL: &str = "class=\"ds-row-count\">";
    let text = &row[row.find(LABEL)? + LABEL.len()..];
    Some(&text[..text.find('<')?])
}

/// The list pane: from the list bar to the end.
fn list(page: &str) -> &str {
    &page[page.find("class=\"list-head\"").unwrap()..]
}

#[tokio::test]
async fn choosing_a_folder_lists_what_the_server_holds_there_and_its_badge_counts_it() {
    let (store, _dir, _) = store().await;
    let (fetcher, _) = counting(Ok(()));
    let (mut dom, seen) = window(store, fetcher).await;
    let before = dioxus_ssr::render(&dom);
    assert!(
        !list(&before).contains("Q3 plan draft"),
        "listed before it was chosen"
    );
    assert_eq!(
        count(row(&before, PROJECTS, "2026")),
        Some("2"),
        "the badge does not count its two unread threads: {}",
        row(&before, PROJECTS, "2026")
    );
    assert_eq!(count(row(&before, RECEIPTS, RECEIPTS)), Some("1"));
    assert!(
        !before.contains("not here to list"),
        "the old tooltip is still there"
    );

    click(&mut dom, seen.folder(PROJECTS));
    settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    let listed = list(&page);
    assert!(
        listed.contains("data-style=\"title\">2026<"),
        "the title is not the leaf: {listed}"
    );
    for subject in ["Q3 plan draft", "Budget for the Q3 plan"] {
        assert!(
            listed.contains(subject),
            "{subject} is not listed: {listed}"
        );
    }
    for subject in ["Your receipt for September", "A newsletter from last year"] {
        assert!(!listed.contains(subject), "{subject} is listed: {listed}");
    }
    // The row's own element carries it, beside the place it names.
    let name = page.find("data-place=\"Projects/2026\"").unwrap();
    let current = page[..name].rfind("aria-selected=").unwrap();
    assert!(
        page[current..].starts_with("aria-selected=\"true\""),
        "the row is not marked as chosen: {}",
        &page[current..name]
    );
    // One account in view: the title names no address.
    assert!(!listed.contains("me@nowhere.example"), "{listed}");
}

#[tokio::test]
async fn opening_fetches_once_per_choice_and_not_again_within_the_minute() {
    let (store, _dir, _) = store().await;
    let (fetcher, calls) = counting(Ok(()));
    let (mut dom, seen) = window(store, fetcher).await;
    settle_quiet(&mut dom).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "fetched before anything was opened"
    );

    click(&mut dom, seen.folder(PROJECTS));
    settle_quiet(&mut dom).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Where the folder stands is the fetching's, not a line in the list bar: opening it no
    // longer writes the status every account shares.
    assert!(
        matches!(
            folder_state(&mut dom, PROJECTS),
            FolderFetch::Fetched { .. }
        ),
        "{:?}",
        folder_state(&mut dom, PROJECTS)
    );

    // Redrawing is not opening.
    dom.mark_dirty(crate::ui::fixtures::opened());
    dom.render_immediate(&mut NoOpMutations);
    settle_quiet(&mut dom).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "a re-render fetched");

    click(&mut dom, seen.folder(RECEIPTS));
    settle_quiet(&mut dom).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2, "another folder is fetched");

    click(&mut dom, seen.folder(PROJECTS));
    settle_quiet(&mut dom).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "fetched again within the minute"
    );

    // An unfollowed folder, drawn by Show All Folders, opens and fetches too.
    let shown = click(&mut dom, seen.one("data-toggle", "folders"));
    click(&mut dom, shown.folder(OLD));
    settle_quiet(&mut dom).await;
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let page = dioxus_ssr::render(&dom);
    assert!(
        list(&page).contains("A newsletter from last year"),
        "{}",
        list(&page)
    );
}

#[tokio::test]
async fn a_fetch_that_fails_is_the_folders_to_say() {
    let (store, _dir, _) = store().await;
    let (fetcher, calls) = counting(Err("the server has no such folder any more"));
    let (mut dom, seen) = window(store, fetcher).await;
    click(&mut dom, seen.folder(RECEIPTS));
    settle_quiet(&mut dom).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        folder_state(&mut dom, RECEIPTS),
        FolderFetch::Refused("the server has no such folder any more".to_owned())
    );
    // And it does not reach the list bar as a failure of every account's sync.
    let page = dioxus_ssr::render(&dom);
    assert!(
        !list(&page).contains("class=\"ds-label status bad\""),
        "{}",
        list(&page)
    );
    // What was already held is still listed.
    assert!(
        list(&page).contains("Your receipt for September"),
        "{}",
        list(&page)
    );
}

#[tokio::test]
async fn an_op_in_a_folder_place_keeps_the_row_while_its_mail_is_still_there() {
    let (store, _dir, threads) = store().await;
    let places = places_with(
        &[],
        &super::folder_places(
            &mail_ui_kit::live::read_now(
                &crate::ui::fixtures::client(&store),
                mail_core::client::query::Accounts,
            )
            .await,
        ),
        &[],
        &mail_logic::vip::Vips::default(),
    );
    let index = places
        .iter()
        .position(|place| folder_of(place).is_some_and(|m| m.path == PROJECTS))
        .unwrap();
    let mut shell = Shell {
        places,
        ..Shell::default()
    };
    shell.select(index);
    let draft = threads[0];

    // Starring changes nothing about where the server holds it.
    mail_core::client::testing::core::act::perform(
        &store,
        mail_domain::On::Conversation(draft),
        Op::SetStar(Star::Starred),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    assert!(
        belongs(
            &crate::ui::fixtures::client(&store),
            &shell,
            draft,
            jiff::Timestamp::now()
        )
        .await,
        "a starred row left"
    );

    // Trashed here, it leaves the folder's list at once (10.11): `InFolder` is held there *and*
    // filed as held, and a trashed message is filed as none of its folders. The server still
    // holds it in the folder until the move is made and seen, and its address stays.
    let trashed = mail_core::client::testing::core::act::perform(
        &store,
        mail_domain::On::Conversation(draft),
        Op::Trash,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    assert!(
        !belongs(
            &crate::ui::fixtures::client(&store),
            &shell,
            draft,
            jiff::Timestamp::now()
        )
        .await,
        "a trashed row stayed"
    );
    // Undone, as a refused move is, it is back.
    assert!(
        mail_core::client::testing::core::act::take_back(&store, &trashed)
            .await
            .is_ok()
    );
    assert!(
        belongs(
            &crate::ui::fixtures::client(&store),
            &shell,
            draft,
            jiff::Timestamp::now()
        )
        .await,
        "an undone trash did not come back"
    );

    // Once the server has moved it and a sync has seen it go, it is out of the folder.
    let mut gone = batch(acct_imap(), PROJECTS);
    gone.gone.push(remote(PROJECTS, 1));
    mail_core::client::testing::core::write::ingest(
        &store,
        &acct_imap(),
        gone,
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    assert!(
        !belongs(
            &crate::ui::fixtures::client(&store),
            &shell,
            draft,
            jiff::Timestamp::now()
        )
        .await,
        "a row that left stayed"
    );

    // Another folder's thread was never this place's.
    assert!(
        !belongs(
            &crate::ui::fixtures::client(&store),
            &shell,
            threads[2],
            jiff::Timestamp::now()
        )
        .await
    );
}

#[tokio::test]
async fn an_empty_folder_that_could_not_be_fetched_says_so_and_does_not_look_empty() {
    let (store, _dir, _) = store().await;
    let (fetcher, _) = counting(Err("the server has no such folder any more"));
    let (mut dom, seen) = window(store, fetcher).await;
    click(&mut dom, seen.folder("Projects"));
    settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    let listed = list(&page);
    assert!(
        listed.contains("load this mailbox")
            && listed.contains("the server has no such folder any more"),
        "{listed}"
    );
}
