//! A row's actions in the running window: a right click lists them all, a pick acts as the old
//! strip's button did (undo included), the row draws no button, and the picks that open a
//! further menu open it.

use crate::ui::app::App;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, Seen, chord, click, dispatching, listed_subjects, menu_names, open_row_menu,
    rebuild_settled, row_action, settle, settle_quiet, settle_until, work,
};
use dioxus::core::{ElementId, VirtualDom};
use mail_core::client::Client;
use mail_core::client::testing::Store;
use mail_domain::*;
use mail_ui_model::copy::menus;
use std::sync::Arc;
use ui_harness::harness::SETTLE_BOUND;

/// How long a step of waiting for a value to land is.
const STEP: std::time::Duration = std::time::Duration::from_millis(5);

struct Window {
    dom: VirtualDom,
    seen: Seen,
    store: Arc<Store>,
    client: Client,
    dana: ThreadId,
    /// Dana's row's subject: the newest conversation in the Inbox, unread, in the inbox.
    subject: String,
    _root: tempfile::TempDir,
}

async fn window() -> Window {
    dispatching();
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let mut dom = VirtualDom::new(App)
        .with_root_context(client.clone())
        .with_root_context(built.dirs.clone());
    let seen = rebuild_settled(&mut dom).await;
    let subject = client
        .stored()
        .thread(built.dana)
        .await
        .unwrap()
        .summary
        .subject;
    Window {
        dom,
        seen,
        store: built.store,
        client,
        dana: built.dana,
        subject,
        _root: built.root,
    }
}

/// How many commits the store has taken: a write of any kind moves it.
fn changes(store: &Store) -> u64 {
    store.generation().borrow().0
}

#[tokio::test]
async fn a_right_click_on_a_row_lists_every_action_it_has() {
    let Window {
        mut dom,
        seen,
        subject,
        ..
    } = window().await;
    open_row_menu(&mut dom, &seen, &subject);
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(&format!("aria-label=\"Actions for {subject}\"")),
        "no menu opened for the row:\n{page}"
    );
    assert_eq!(
        menu_names(&page),
        [
            menus::REPLY,
            menus::REPLY_ALL,
            menus::FORWARD,
            menus::MARK_AS_READ,
            menus::STAR,
            menus::FLAG,
            menus::PIN,
            menus::SNOOZE,
            menus::LABEL,
            menus::MOVE_TO,
            menus::COPY_TO,
            menus::ARCHIVE,
            menus::MOVE_TO_TRASH,
            menus::ADD_TO_VIPS,
        ]
    );
    // A context menu at the pointer, its groups ruled apart.
    assert!(page.contains("data-placement=\"context\""), "{page}");
}

#[tokio::test]
async fn mark_as_read_from_the_menu_is_undone_like_any_op() {
    let Window {
        mut dom,
        seen,
        client,
        dana,
        subject,
        ..
    } = window().await;
    let read = async || client.stored().thread(dana).await.unwrap().summary.read;
    assert_eq!(read().await, ReadState::Unread);
    row_action(&mut dom, &seen, &subject, menus::MARK_AS_READ).await;
    settle_quiet(&mut dom).await;
    assert_eq!(read().await, ReadState::Read);
    chord(
        &mut dom,
        "z",
        crate::ui::fixtures::PRIMARY,
        ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    settle_quiet(&mut dom).await;
    assert_eq!(
        read().await,
        ReadState::Unread,
        "⌘Z did not take the read back"
    );
}

/// Move to…, picked from the reader's ⋯, opens its folders there and nowhere else, and holds
/// the window's letter keys while it is open, as the row's menus do: an E typed toward its search
/// does not archive the open conversation. Esc puts it away.
#[tokio::test]
async fn the_readers_move_menu_holds_the_keys_and_opens_once() {
    let Window {
        mut dom,
        seen,
        store,
        client,
        dana,
        subject,
        ..
    } = window().await;
    let opened = click(&mut dom, crate::ui::fixtures::row_named(&seen, &subject));
    let mut opened = settle(&mut dom, opened);
    // The reader draws its ⋯ once the conversation it opened on is read.
    for _ in 0..50 {
        if !opened
            .all("aria-label", mail_ui_model::copy::aria::MORE)
            .is_empty()
        {
            break;
        }
        opened = opened.merge(crate::ui::fixtures::settle_quiet_seen(&mut dom).await);
    }
    // What else the reader reads (whom the person knows, the sender's checks) may draw it again.
    opened = opened.merge(crate::ui::fixtures::settle_quiet_seen(&mut dom).await);
    let more = *opened
        .all("aria-label", mail_ui_model::copy::aria::MORE)
        .last()
        .unwrap_or_else(|| panic!("the reader has no ⋯"));
    let pressed = click(&mut dom, more);
    let mut menu = settle(&mut dom, pressed);
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut menu,
        std::time::Duration::from_millis(5),
        ui_harness::harness::SETTLE_BOUND,
        |dom| dioxus_ssr::render(dom).contains("ds-menu-item"),
    )
    .await;
    crate::ui::fixtures::pick_named(&mut dom, &menu, menus::MOVE_TO).await;
    let page = dioxus_ssr::render(&dom);
    assert_eq!(
        page.matches("aria-placeholder=\"Move to…\"").count(),
        1,
        "the folders are not open once, under the ⋯:\n{page}"
    );
    let changed = changes(&store);
    crate::ui::fixtures::key(&mut dom, "e");
    assert_eq!(changes(&store), changed, "E acted with Move to… open");
    settle_quiet(&mut dom).await;
    assert!(
        client
            .stored()
            .thread(dana)
            .await
            .unwrap()
            .summary
            .mailboxes
            .contains(MailboxRole::Inbox),
        "E archived the conversation under Move to…"
    );
    crate::ui::fixtures::key(&mut dom, "Escape");
    let page = dioxus_ssr::render(&dom);
    assert_eq!(
        page.matches("aria-placeholder=\"Move to…\"").count(),
        0,
        "Esc left it open"
    );
}

#[tokio::test]
async fn snooze_from_the_menu_opens_the_snooze_menu() {
    let Window {
        mut dom,
        seen,
        store,
        subject,
        ..
    } = window().await;
    let changed = changes(&store);
    row_action(&mut dom, &seen, &subject, menus::SNOOZE).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(menus::CHOOSE_TIME),
        "Snooze… did not open the snooze menu:\n{page}"
    );
    assert_eq!(changes(&store), changed, "opening the snooze menu snoozed");
}

/// The owner's report: right-clicking an archived conversation offered Archive. In the Archive,
/// its menu offers the way back, Move to Inbox, and not Archive.
#[tokio::test]
async fn an_archived_conversation_s_menu_offers_move_to_inbox_and_not_archive() {
    let Window {
        mut dom,
        seen,
        client,
        dana,
        subject,
        ..
    } = window().await;
    assert!(mail_ui_kit::ops::apply_op(&client, dana, OpKind::Archive).await);
    let archive = seen.one("data-place", "Archive");
    let mut seen = seen.merge(click(&mut dom, archive));
    for _ in 0..12 {
        if tokio::time::timeout(std::time::Duration::from_millis(60), dom.wait_for_work())
            .await
            .is_err()
        {
            break;
        }
        let mut more = Seen::default();
        dom.render_immediate(&mut more);
        seen = seen.merge(more);
    }
    let seen = settle(&mut dom, seen);
    assert!(
        listed_subjects(&dioxus_ssr::render(&dom)).contains(&subject),
        "the Archive does not list the archived conversation"
    );
    open_row_menu(&mut dom, &seen, &subject);
    let names = menu_names(&dioxus_ssr::render(&dom));
    assert!(
        names.iter().any(|name| name == menus::MOVE_TO_INBOX),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|name| name == menus::ARCHIVE),
        "{names:?}"
    );
}

/// A reply being written marks its conversation's row from what is stored, with nothing this
/// window remembers of it, and the mark goes when the draft does.
#[tokio::test]
async fn a_stored_reply_draft_marks_its_conversations_row_until_it_is_deleted() {
    let Window {
        mut dom,
        mut seen,
        store,
        client,
        dana,
        _root,
        ..
    } = window().await;
    assert!(!dioxus_ssr::render(&dom).contains("data-reply-draft"));

    let thread = client.stored().thread(dana).await.unwrap();
    let answered = thread.messages[0];
    crate::ui::fixtures::identify(&store, thread.summary.account.clone(), "me@example.test").await;
    let reply = mail_core::client::testing::in_write!(store, |write| {
        let mut draft = mail_core::client::testing::core::compose::draft_new(
            &mut write,
            thread.summary.account.clone(),
            &[],
            "",
            "",
            jiff::Timestamp::now(),
            &mail_logic::compose::Writing::PLAIN,
        )
        .await
        .unwrap();
        draft.in_reply_to = Some(answered);
        mail_core::client::testing::core::write::apply(
            &mut write,
            &draft.account,
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::DraftUpsert(Box::new(draft.clone()))],
            },
            draft.updated,
        )
        .await
        .unwrap();
        draft.id
    });
    let marked = |dom: &VirtualDom| dioxus_ssr::render(dom).contains("data-reply-draft");
    settle_until(&mut dom, &mut seen, STEP, SETTLE_BOUND, marked).await;
    let page = dioxus_ssr::render(&dom);
    assert!(marked(&dom), "no mark for a stored reply draft:\n{page}");
    assert!(
        page.contains(mail_ui_model::copy::aria::UNSENT_REPLY),
        "the mark has no name:\n{page}"
    );

    client.compose().discard(reply).await.unwrap();
    settle_until(&mut dom, &mut seen, STEP, SETTLE_BOUND, |dom| !marked(dom)).await;
    assert!(!marked(&dom), "the mark stayed after its draft went");
}
