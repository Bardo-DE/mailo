//! The Folders section against a real store: a round trip through the window's own function,
//! and the section as the frame draws it.

use super::super::app::App;
use super::folder_act::{load, perform, refused};
use super::folder_tests::{acct_imap, acct_pop, folder, shape};
use super::folder_tree::{Show, arrange};
use crate::ui::fixtures::{
    chord, click, dispatching, empty, fetched, kept_blob, later, put_folders, rebuild_settled,
    right_click, type_into,
};
use dioxus::prelude::*;
use dioxus_core::ElementId;
use mail_core::client::testing::core::act::take_back;
use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::folder::Refusal;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use std::sync::Arc;

async fn configure(store: &Store, id: AccountId, preset: presets::Preset) {
    seed::add_planned(store, &id, &preset.plan, Some(&preset.expected_caps)).await;
}

/// One acct_imap() account whose folders have been listed, nested and with a special use among them.
async fn imap_store() -> (Arc<Store>, tempfile::TempDir) {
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
    configure(
        &store,
        acct_imap(),
        presets::manual("me@nowhere.example", &manual, jiff::Timestamp::now()),
    )
    .await;
    let mut sent = folder("Sent", Some('/'));
    sent.special = Some(SpecialUse::Sent);
    let mut old = folder("Old news", Some('/'));
    old.subscription = Subscription::Unsubscribed;
    put_folders(
        &store,
        &acct_imap(),
        vec![
            folder("INBOX", Some('/')),
            sent,
            folder("Projects", Some('/')),
            folder("Projects/2026", Some('/')),
            folder("收據", Some('/')),
            old,
        ],
    )
    .await;
    // Its folders were listed by a pass, so it has been fetched: the list is not waiting for a
    // first mail, which would draw its placeholder rows beside the menus these tests open.
    fetched(&store, &acct_imap(), "INBOX").await;
    (store, dir)
}

async fn add_pop(store: &Store) {
    let manual = presets::ManualPop3 {
        pop3: mail_domain::Endpoint {
            host: "pop.nowhere.example".to_owned(),
            port: 995,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    configure(
        store,
        acct_pop(),
        presets::manual_pop3("you@nowhere.example", &manual),
    )
    .await;
}

async fn drawn(store: &Arc<Store>) -> String {
    arrange(
        &load(
            &mail_ui_kit::live::read_now(
                &crate::ui::fixtures::client(store),
                mail_core::client::query::Accounts,
            )
            .await,
            &mail_ui_kit::space::Scope::Accounts(vec![acct_imap()]),
        ),
        Show::Followed,
    )
    .map(|section| shape(&section.trees[0].nodes))
    .unwrap_or_default()
}

#[tokio::test]
async fn made_renamed_and_deleted_through_the_window_and_each_undone() {
    let (store, _dir) = imap_store().await;
    let before = drawn(&store).await;
    assert_eq!(before, "Projects (2026), 收據");
    let queued = async |store: &Store| seed::outbox_ops(store, &acct_imap()).await.len();

    let create = FolderWork::Create {
        path: "Projects/Receipts".to_owned(),
    };
    let made = perform(
        &crate::ui::fixtures::client(&store),
        acct_imap(),
        create,
        Some('/'),
    )
    .await
    .unwrap();
    assert_eq!(made.said, "Folder “Receipts” made");
    assert_eq!(drawn(&store).await, "Projects (2026, Receipts), 收據");

    let rename = FolderWork::Rename {
        from: "Projects/Receipts".to_owned(),
        to: "Projects/Bills".to_owned(),
    };
    let moved = perform(
        &crate::ui::fixtures::client(&store),
        acct_imap(),
        rename,
        Some('/'),
    )
    .await
    .unwrap();
    assert_eq!(moved.said, "“Receipts” renamed to “Bills”");
    assert_eq!(drawn(&store).await, "Projects (2026, Bills), 收據");

    let delete = FolderWork::Delete {
        path: "Projects/Bills".to_owned(),
        non_empty: NonEmpty::Refuse,
    };
    let gone = perform(
        &crate::ui::fixtures::client(&store),
        acct_imap(),
        delete,
        Some('/'),
    )
    .await
    .unwrap();
    assert_eq!(gone.said, "Folder “Bills” deleted");
    assert_eq!(drawn(&store).await, "Projects (2026), 收據");
    assert_eq!(queued(&store).await, 3, "each was queued for the server");

    // Undone newest first, as ⌘Z does, and each tells the server the reverse.
    assert!(take_back(&store, gone.undo.as_ref().unwrap()).await);
    assert_eq!(drawn(&store).await, "Projects (2026, Bills), 收據");
    assert!(take_back(&store, moved.undo.as_ref().unwrap()).await);
    assert_eq!(drawn(&store).await, "Projects (2026, Receipts), 收據");
    assert!(take_back(&store, made.undo.as_ref().unwrap()).await);
    assert_eq!(drawn(&store).await, before);
    let sent: Vec<ProtoOp> = seed::outbox_ops(&store, &acct_imap()).await;
    assert_eq!(
        sent[3..],
        [
            ProtoOp::Folder(FolderWork::Create {
                path: "Projects/Bills".to_owned()
            }),
            ProtoOp::Folder(FolderWork::Rename {
                from: "Projects/Bills".to_owned(),
                to: "Projects/Receipts".to_owned()
            }),
            ProtoOp::Folder(FolderWork::Delete {
                path: "Projects/Receipts".to_owned(),
                non_empty: NonEmpty::Refuse
            }),
        ]
    );
}

#[tokio::test]
async fn following_is_undone_too_and_a_refusal_changes_nothing() {
    let (store, _dir) = imap_store().await;
    let stop = FolderWork::Subscribe {
        path: "收據".to_owned(),
        subscription: Subscription::Unsubscribed,
    };
    let done = perform(
        &crate::ui::fixtures::client(&store),
        acct_imap(),
        stop,
        Some('/'),
    )
    .await
    .unwrap();
    assert_eq!(done.said, "Stopped following “收據”");
    assert_eq!(drawn(&store).await, "Projects (2026)");
    assert!(take_back(&store, done.undo.as_ref().unwrap()).await);
    assert_eq!(drawn(&store).await, "Projects (2026), 收據");

    let before = seed::outbox_ops(&store, &acct_imap()).await.len();
    let taken = FolderWork::Create {
        path: "Projects".to_owned(),
    };
    let refusal = perform(
        &crate::ui::fixtures::client(&store),
        acct_imap(),
        taken,
        Some('/'),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused(&refusal),
        "A folder called “Projects” already exists."
    );
    let sent = FolderWork::Rename {
        from: "Sent".to_owned(),
        to: "Posted".to_owned(),
    };
    let refusal = perform(
        &crate::ui::fixtures::client(&store),
        acct_imap(),
        sent,
        Some('/'),
    )
    .await
    .unwrap_err();
    assert!(refused(&refusal).contains("Sent folder"), "{refusal}");
    assert_eq!(seed::outbox_ops(&store, &acct_imap()).await.len(), before);
}

#[tokio::test]
async fn a_delete_that_takes_mail_is_asked_first_and_offers_no_undo() {
    let (store, _dir) = imap_store().await;
    let mailbox = MailboxRef {
        account: acct_imap(),
        path: "收據".to_owned(),
    };
    let raw = kept_blob(&store, b"x").await;
    let message = Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: acct_imap(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("r1@example.test").unwrap()),
        date: jiff::Timestamp::now(),
        from: Some(Address {
            name: None,
            email: "shop@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "receipt".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: None,
        read: ReadState::Read,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    mail_core::client::testing::core::write::ingest(
        &store,
        &acct_imap(),
        Ingest {
            mailbox: mailbox.clone(),
            validity: UidValidity::Same,
            cursor: None,
            messages: vec![Fetched {
                remote: RemoteRef::Imap {
                    mailbox: "收據".to_owned(),
                    uidvalidity: 1,
                    uid: 7,
                },
                key: message.key.clone(),
                raw,
                message,
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let asked = perform(
        &crate::ui::fixtures::client(&store),
        acct_imap(),
        FolderWork::Delete {
            path: "收據".to_owned(),
            non_empty: NonEmpty::Refuse,
        },
        Some('/'),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        asked,
        Refusal::Folder(FolderError::NotEmpty { messages: 1, .. })
    ));
    let done = perform(
        &crate::ui::fixtures::client(&store),
        acct_imap(),
        FolderWork::Delete {
            path: "收據".to_owned(),
            non_empty: NonEmpty::Allow,
        },
        Some('/'),
    )
    .await
    .unwrap();
    assert_eq!(done.said, "Folder “收據” deleted with its mail");
    assert_eq!(done.undo, None, "a name comes back, the mail would not");
    assert_eq!(drawn(&store).await, "Projects (2026)");
}

// ---- the section on the frame ------------------------------------------------------------

async fn frame(store: Arc<Store>) -> String {
    let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
    rebuild_settled(&mut dom).await;
    dioxus_ssr::render(&dom)
}

#[tokio::test]
async fn the_section_draws_nested_folders_and_leaves_out_places_and_unfollowed_ones() {
    let (store, _dir) = imap_store().await;
    let page = frame(store).await;
    assert!(page.contains(">Folders"), "{page}");
    for name in ["Projects", "Projects/2026", "收據"] {
        assert!(
            page.contains(&format!("data-folder=\"{name}\"")),
            "{name} is not drawn: {page}"
        );
    }
    for name in ["INBOX", "Sent", "Old news"] {
        assert!(
            !page.contains(&format!("data-folder=\"{name}\"")),
            "{name} is drawn: {page}"
        );
    }
    // 2026 is inside Projects: Projects is an outline branch, and its row is followed by 2026's.
    let projects = page.find("data-folder=\"Projects\"").unwrap();
    assert!(
        page[..projects].rfind("class=\"ds-row-branch\"").is_some(),
        "Projects is not a branch: {page}"
    );
    assert!(
        page[projects..].contains("data-folder=\"Projects/2026\""),
        "{page}"
    );
    assert!(
        page.contains(mail_ui_model::copy::menus::SHOW_ALL_FOLDERS),
        "{page}"
    );
}

#[tokio::test]
async fn a_pop3_scope_has_no_section() {
    let (store, _dir) = empty().await;
    add_pop(&store).await;
    let page = frame(store).await;
    assert!(!page.contains(">Folders"), "{page}");
}

#[tokio::test]
async fn the_menu_and_the_field_are_the_shared_ones_and_styled() {
    dispatching();
    let (store, _dir) = imap_store().await;
    let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
    let seen = rebuild_settled(&mut dom).await;
    // A folder's menu is its right-click, as a place's is.
    let mut seen = right_click(&mut dom, seen.folder("Projects"));
    // the UI kit's menu floats in the root's overlay, drawn on the render after it is asked for.
    for _ in 0..8 {
        dom.process_events();
        let mut more = crate::ui::fixtures::Seen::default();
        dom.render_immediate(&mut more);
        seen = seen.merge(more);
    }
    let menu = dioxus_ssr::render(&dom);
    assert!(menu.contains("class=\"ds-menu"), "{menu}");
    use mail_ui_model::copy::menus;
    for item in [
        menus::NEW_FOLDER_INSIDE,
        menus::RENAME,
        menus::STOP_FOLLOWING,
        menus::DELETE,
    ] {
        assert!(menu.contains(item), "{item} missing: {menu}");
    }
    // The first item is New Folder Inside.
    let first = seen.fixed("class", "ds-menu-item")[0];
    let picked = click(&mut dom, first);
    let seen = picked.merge(later(&mut dom).await);
    let field = seen.one("aria-placeholder", mail_ui_model::copy::fields::NEW_FOLDER);
    type_into(&mut dom, field, "a/b");
    chord(&mut dom, "Enter", Modifiers::empty(), field);
    let naming = dioxus_ssr::render(&dom);
    // The shared field: the UI kit's `TextField`, without its bezel.
    assert!(
        naming.contains("class=\"ds-input\" autocomplete=\"off\" data-variant=\"plain\""),
        "{naming}"
    );
    assert!(
        naming.contains("A folder name can’t contain “/”"),
        "the refusal is not said: {naming}"
    );
    let offences = crate::ui::style::tests::markup_offences(&(menu + &naming));
    assert!(offences.is_empty(), "the markup lint: {offences:#?}");
}

/// The window with `Projects`' menu open and its Rename picked, and the rename field.
async fn renaming_projects() -> (VirtualDom, ElementId, Arc<Store>, tempfile::TempDir) {
    let (store, dir) = imap_store().await;
    let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
    let seen = rebuild_settled(&mut dom).await;
    let mut seen = right_click(&mut dom, seen.folder("Projects"));
    for _ in 0..8 {
        dom.process_events();
        let mut more = crate::ui::fixtures::Seen::default();
        dom.render_immediate(&mut more);
        seen = seen.merge(more);
    }
    // The menu's items in order: New Folder Inside, then Rename.
    let rename = seen.fixed("class", "ds-menu-item")[1];
    let picked = click(&mut dom, rename);
    let field = picked
        .merge(later(&mut dom).await)
        .one("aria-placeholder", mail_ui_model::copy::fields::FOLDER_NAME);
    (dom, field, store, dir)
}

/// The rename field: the UI kit's `TextField` in the row's words, in place of the name.
fn editing_markup(page: &str) -> Option<&str> {
    let at = page.find("aria-label=\"Folder name\"")?;
    let start = page[..at].rfind("<input")?;
    let end = page[at..].find("/>").map_or(page.len(), |end| at + end);
    Some(&page[start..end])
}

#[tokio::test]
async fn a_rename_is_written_in_the_name_s_place_and_enter_makes_it() {
    dispatching();
    let (mut dom, field, store, _dir) = renaming_projects().await;
    let page = dioxus_ssr::render(&dom);
    let slot = editing_markup(&page).unwrap_or_else(|| panic!("no editing slot:\n{page}"));
    assert!(
        slot.contains("class=\"ds-input\" autocomplete=\"off\" data-variant=\"plain\"")
            && slot.contains("value=\"Projects\""),
        "{slot}"
    );
    type_into(&mut dom, field, "Plans");
    chord(&mut dom, "Enter", Modifiers::empty(), field);
    crate::ui::fixtures::settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(editing_markup(&page).is_none(), "Enter left the field");
    let paths: Vec<String> = crate::ui::fixtures::client(&store)
        .stored()
        .folders(acct_imap())
        .await
        .unwrap()
        .into_iter()
        .map(|folder| folder.path)
        .collect();
    assert!(paths.contains(&"Plans".to_owned()), "{paths:?}");
    assert!(!paths.contains(&"Projects".to_owned()), "{paths:?}");
}

#[tokio::test]
async fn several_accounts_are_each_named_over_their_folders() {
    let (store, _dir) = imap_store().await;
    let other = account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000f3"));
    let manual = presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.elsewhere.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.elsewhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    configure(
        &store,
        other.clone(),
        presets::manual("me@elsewhere.example", &manual, jiff::Timestamp::now()),
    )
    .await;
    let mut lists = folder("Lists", Some('.'));
    lists.account = other.clone();
    let mut inbox = folder("INBOX", Some('.'));
    inbox.account = other.clone();
    put_folders(&store, &other, vec![inbox, lists]).await;
    // One Space over both accounts: the window lists the folders of the Space's accounts.
    let spaces = mail_ui_kit::space::built(
        vec![(
            "Mail".to_owned(),
            ui_components::prelude::SpaceLook::default(),
            mail_ui_kit::space::Mail::of(vec![acct_imap(), other.clone()]),
        )],
        0,
    );
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(spaces);
    rebuild_settled(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("me@elsewhere.example"), "{page}");
    let offences = crate::ui::style::tests::markup_offences(&page);
    assert!(offences.is_empty(), "the markup lint: {offences:#?}");
}
