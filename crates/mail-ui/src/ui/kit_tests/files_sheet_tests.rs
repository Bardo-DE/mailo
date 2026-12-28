//! The sheets as drawn, every class they use styled, a file of each to look at, and local folders
//! as the frame draws them: named so, and with nothing to sync.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use ui_components::prelude::*;

use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::*;

use crate::ui::fixtures::{Seen, click, dispatching, drain_seen, rebuild_settled};
use mail_ui_kit::files::work::{Dest, Looked, import_now, look};
use mail_ui_kit::files::{FilesSheet, Phase, Report};
use mail_ui_kit::view::{FileSheet, Shell};

/// The first render, then the ones after it, keeping every attribute they set: a the UI kit sheet is
/// drawn a frame after the one that asked for it, on the UI kit's clock.
async fn landed(dom: &mut VirtualDom) -> Seen {
    let mut seen = rebuild_settled(dom).await;
    for _ in 0..40 {
        let quiet = std::time::Duration::from_millis(150);
        if !crate::ui::fixtures::work_within(dom, quiet).await {
            break;
        }
        dom.render_immediate(&mut seen);
    }
    seen.merge(drain_seen(dom))
}

/// The sheet `open` names, alone.
#[component]
fn Sheet(open: FileSheet) -> Element {
    let shell = use_signal(|| Shell {
        files: Some(open.clone()),
        ..Shell::default()
    });
    // Inside a the UI kit root, as the window has it: the sheet's menu floats in its overlay.
    rsx! {
        Ds {
            appearance: Appearance::default(),
            material: Material::Window,
            stylesheet: ui_components::assembly::ds::Inject::Host,
            FilesSheet { shell }
        }
    }
}

/// The sheet over `store`, suggesting and starting in `saves` rather than the downloads directory.
fn sheet(store: &Arc<Store>, saves: &Path, open: FileSheet) -> VirtualDom {
    VirtualDom::new_with_props(Sheet, SheetProps { open })
        .with_root_context(crate::ui::fixtures::client(store))
        .with_root_context(mail_ui_kit::files::SaveDir(saves.to_owned()))
}

/// The progress line in every phase a run passes through.
#[component]
fn Phases() -> Element {
    rsx! {
        for phase in [
            Phase::Running { done: 500, of: 1204 },
            Phase::Finished("1204 message(s) read; 1204 kept in local folders; 0 already there".to_owned()),
            Phase::Failed("There is nothing at ~/gone.mbox.".to_owned()),
        ] {
            div { class: "sheet-form", Report { phase, verb: "Importing" } }
        }
    }
}

/// A Maildir of two under `under`.
fn a_maildir(under: &Path) -> PathBuf {
    let root = under.join("Takeout");
    for sub in ["cur", "new", "tmp"] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    let info = mail_domain::archive::maildir::INFO;
    for (name, subject) in [
        (format!("1699363251.M1.host{info}2,S"), "Lunch"),
        ("1699363252.M2.host".to_owned(), "Tea"),
    ] {
        std::fs::write(
            root.join("cur").join(name),
            format!(
                "Message-ID: <{subject}@example.test>\nFrom: ada@example.test\n\
                 Subject: {subject}\nDate: Tue, 07 Nov 2023 13:20:51 +0000\n\nhello\n"
            ),
        )
        .unwrap();
    }
    root
}

/// Keep `root`'s mail in local folders, as the sheet's Import does.
async fn import_locally(store: &Arc<Store>, root: &Path) -> AccountId {
    let Looked::Mail { source, .. } = look(root) else {
        panic!("{} is not mail", root.display());
    };
    import_now(
        &crate::ui::fixtures::client(store),
        &source,
        &Dest::Local,
        jiff::Timestamp::now(),
        |_| {},
    )
    .await
    .unwrap();
    mail_core::client::testing::core::account::local(store, jiff::Timestamp::now())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_import_sheet_says_what_is_at_the_path_and_where_it_goes() {
    dispatching();
    let (store, dir) = crate::ui::fixtures::seeded().await;
    let root = a_maildir(dir.path());
    let mut dom = sheet(
        &store,
        dir.path(),
        FileSheet::Import {
            path: root.display().to_string(),
        },
    );
    let seen = landed(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("Maildir, 2 messages"), "{page}");
    assert!(page.contains("Local folders"), "{page}");
    click(
        &mut dom,
        seen.one("aria-label", "Import into: Local folders"),
    );
    crate::ui::fixtures::drain(&mut dom);
    // The menu is drawn a frame after the click, over the folders the sheet reads.
    crate::ui::fixtures::settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("This computer"),
        "the menu did not open: {page}"
    );
}

#[tokio::test]
async fn the_import_sheet_refuses_in_words() {
    dispatching();
    let (store, dir) = crate::ui::fixtures::seeded().await;
    let gone = dir.path().join("gone.mbox");
    let mut dom = sheet(
        &store,
        dir.path(),
        FileSheet::Import {
            path: gone.display().to_string(),
        },
    );
    landed(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(&format!("Nothing at {}.", gone.display())),
        "{page}"
    );
    // The sheet's Import button is the one that answers Return.
    let at = page
        .find("data-answers=\"return\"")
        .unwrap_or_else(|| panic!("no Import button: {page}"));
    let start = page[..at].rfind('<').unwrap();
    let end = at + page[at..].find('>').unwrap();
    assert!(
        page[start..end].contains("aria-disabled=\"true\""),
        "Import is offered for nothing: {page}"
    );
}

#[tokio::test]
async fn the_export_sheet_refuses_a_folder_the_sandbox_does_not_share() {
    dispatching();
    let (store, dir) = crate::ui::fixtures::seeded().await;
    let export = FileSheet::Export {
        query: "inbox".to_owned(),
        place: None,
    };
    let refusal = mail_ui_model::copy::errors::NOT_SHARED_BY_SANDBOX;
    // (what the sandbox shares, whether the suggested path in `dir` is refused)
    let cases = [
        (dir.path().join("shared"), true),
        (dir.path().to_owned(), false),
    ];
    for (shared, refused) in cases {
        let mut dom = sheet(&store, dir.path(), export.clone())
            .with_root_context(mail_ui_kit::files::Sandbox::new(vec![shared]));
        landed(&mut dom).await;
        let page = dioxus_ssr::render(&dom);
        assert_eq!(page.contains(refusal), refused, "{page}");
    }
}

/// Both sheets, the destination menu open, and every phase of a run.
async fn every_state(store: &Arc<Store>, root: &Path) -> String {
    let mut import = sheet(
        store,
        root,
        FileSheet::Import {
            path: root.display().to_string(),
        },
    );
    let seen = landed(&mut import).await;
    click(
        &mut import,
        seen.one("aria-label", "Import into: Local folders"),
    );
    let mut export = sheet(
        store,
        root,
        FileSheet::Export {
            query: "inbox".to_owned(),
            place: None,
        },
    );
    crate::ui::fixtures::rebuild_settled(&mut export).await;
    let mut phases = VirtualDom::new(Phases);
    crate::ui::fixtures::rebuild_settled(&mut phases).await;
    dioxus_ssr::render(&import) + &dioxus_ssr::render(&export) + &dioxus_ssr::render(&phases)
}

/// Both sheets and every phase of a run draw.
#[tokio::test]
async fn the_file_sheets_draw_every_phase() {
    dispatching();
    let (store, dir) = crate::ui::fixtures::seeded().await;
    let markup = every_state(&store, &a_maildir(dir.path())).await;
    for class in ["ds-progress", "role=\"alert\""] {
        assert!(markup.contains(class), "{class} was not drawn");
    }
}

/// Whether the window offers a sync: the sync mark at the sidebar's foot.
fn syncs(page: &str) -> bool {
    page.contains(&format!(
        "aria-label=\"{}\"",
        mail_ui_model::copy::aria::SYNC_NOW
    ))
}

#[tokio::test]
async fn local_folders_leak_no_address_and_have_nothing_to_sync() {
    dispatching();
    let (store, dir) = crate::ui::fixtures::seeded().await;
    let local = import_locally(&store, &a_maildir(dir.path())).await;
    // One Space showing every account, the IMAP one among them.
    let known = mail_ui_kit::data::known_accounts(&crate::ui::fixtures::client(&store))
        .await
        .expect("the accounts");
    let everything = mail_ui_kit::space::built(
        vec![(
            "Mail".to_owned(),
            ui_components::prelude::SpaceLook::default(),
            mail_ui_kit::space::Mail::of(known),
        )],
        0,
    );
    let mut dom = VirtualDom::new(crate::ui::app::App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(everything);
    landed(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        syncs(&page),
        "an IMAP account is in view, so there is a sync: {page}"
    );
    assert!(
        !page.contains("local folders"),
        "the address leaked: {page}"
    );

    // A Space over the local folders alone, on screen; the IMAP account is in no Space.
    let alone = mail_ui_kit::space::first_run(std::slice::from_ref(&local));
    let mut dom = VirtualDom::new(crate::ui::app::App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(alone);
    landed(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    // One Space draws no name over the sidebar, so nothing here says whose mail it is.
    assert!(!syncs(&page), "local folders offered a sync");

    // Local folders alone: nothing in the window syncs.
    let (only, dir) = crate::ui::fixtures::empty().await;
    import_locally(&only, &a_maildir(dir.path())).await;
    let page = crate::ui::fixtures::markup(only).await;
    assert!(!syncs(&page), "local folders alone offered a sync: {page}");
}

#[tokio::test]
async fn local_folders_send_nothing_and_tell_no_server() {
    let (store, dir) = crate::ui::fixtures::seeded().await;
    let client = crate::ui::fixtures::client(&store);
    let sending_before = client.compose().sending_accounts().await;
    let local = import_locally(&store, &a_maildir(dir.path())).await;
    assert_eq!(client.compose().sending_accounts().await, sending_before);
    assert!(
        client
            .compose()
            .account_for(
                Some(presets::LOCAL_FOLDERS),
                &mail_logic::compose::Writing::PLAIN
            )
            .await
            .is_err(),
        "local folders were offered as a From"
    );

    let thread = client
        .stored()
        .threads(
            &mail_ui_kit::space::Scope::All,
            &Query {
                filter: Filter::Account(local.clone()),
                sort: Sort {
                    property: Property::Date,
                    dir: SortDir::Desc,
                },
                page: PageReq {
                    after: None,
                    limit: 10,
                },
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
        .items[0]
        .clone();
    assert_eq!(thread.star, Star::Unstarred);
    assert!(mail_ui_kit::ops::apply_op(&client, thread.id, OpKind::Star).await);
    let starred = client
        .stored()
        .thread(thread.id)
        .await
        .unwrap()
        .summary
        .star;
    assert_eq!(starred, Star::Starred, "starring local mail works");
    assert!(
        seed::outbox_ops(&store, &local).await.is_empty(),
        "local folders' outbox is never drained, so nothing is put in it"
    );
}
