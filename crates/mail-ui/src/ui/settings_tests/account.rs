//! Settings' Account page, over the reference fixture: an account's tile turns it to that account,
//! Remove Account… asks before it removes and then the page is another's, and the window opens on
//! the page when the main window asks for it.

use crate::settings::window::account::Seams;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, Seen, Work, click, dispatching, press, rebuild_into, work,
};
use crate::ui::settings::settings_root;
use crate::ui::settings_tests::window::{opened_on, settled};
use dioxus::core::VirtualDom;
use mail_domain::AccountId;
use mail_proto::Storage;
use mail_ui_kit::data::account_rows;
use mail_ui_kit::settings_at::{SettingsAsked, SettingsAt};
use mail_ui_kit::view::PageId;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The account the tests open.
const ADDRESS: &str = "poh@acme.example";

async fn poh(built: &Work) -> AccountId {
    account_rows(&crate::ui::fixtures::client(&built.store))
        .await
        .into_iter()
        .find(|row| row.address == ADDRESS)
        .map(|row| row.id)
        .unwrap_or_else(|| panic!("the fixture has no {ADDRESS}"))
}

/// The Settings window on `ADDRESS`'s page, by its tile.
pub(in crate::ui) async fn pushed(built: &Work) -> (VirtualDom, Seen) {
    let (mut dom, seen) = opened_on(built, PageId::ACCOUNT).await;
    let row = seen.one("aria-label", ADDRESS);
    let seen = seen
        .merge(click(&mut dom, row))
        .merge(settled(&mut dom).await);
    (dom, seen)
}

/// `ADDRESS`'s Advanced page, pushed over its own.
pub(in crate::ui) async fn advanced(built: &Work) -> (VirtualDom, Seen) {
    let (mut dom, seen) = pushed(built).await;
    let seen = open_advanced(&mut dom, seen).await;
    (dom, seen)
}

async fn open_advanced(dom: &mut VirtualDom, seen: Seen) -> Seen {
    let row = *seen
        .all("id", crate::settings::window::account::ADVANCED_ROW)
        .last()
        .expect("the Advanced row");
    let opened = click(dom, row);
    seen.merge(opened).merge(settled(dom).await)
}

/// Whether the page shown is `ADDRESS`'s, which its last button names.
fn on_account_page(page: &str) -> bool {
    page.contains(&format!(r#"aria-label="Remove {ADDRESS}""#))
}

/// Render until `done` holds of the page, bounded by the wall clock: the removal and the list's
/// refresh each land from a task, so on a slow runner they can come after any fixed number of
/// quiet frames. Waits for the state, not for quiet; the page comes back for the failure message.
async fn until(dom: &mut VirtualDom, done: impl Fn(&str) -> bool) -> (bool, String) {
    let started = std::time::Instant::now();
    loop {
        let page = dioxus_ssr::render(dom);
        if done(&page) {
            return (true, page);
        }
        if started.elapsed() > Duration::from_secs(30) {
            return (false, page);
        }
        if tokio::time::timeout(Duration::from_millis(80), dom.wait_for_work())
            .await
            .is_ok()
        {
            dom.render_immediate(&mut Seen::default());
        }
    }
}

/// The alert's destructive button: the last destructive control drawn, after the page's own.
fn alert_confirm(seen: &Seen) -> dioxus::core::ElementId {
    *seen
        .all("data-role", "destructive")
        .last()
        .expect("the alert has a destructive button")
}

#[tokio::test]
async fn an_account_s_page_holds_its_settings_and_ends_in_its_removal() {
    let built = work().await;
    let (dom, _) = pushed(&built).await;
    let page = dioxus_ssr::render(&dom);
    assert!(on_account_page(&page), "{page}");
    assert!(
        !page.contains("Receiving"),
        "the servers are Advanced's: {page}"
    );
    assert!(page.contains("data-page=\"Account\""), "{page}");
    // What is changed most often first, and Remove Account… last, alone.
    let mut from = 0;
    for drawn in [
        mail_ui_model::copy::fields::account::DESCRIPTION.to_owned(),
        mail_ui_model::copy::fields::NOTIFY_OF_NEW_MAIL.to_owned(),
        mail_ui_model::copy::fields::CHECK_FOR_NEW_MAIL.to_owned(),
        mail_ui_model::copy::fields::DOWNLOAD_ALL_MAIL.to_owned(),
        mail_ui_model::copy::headers::SENDING_AS.to_owned(),
        mail_ui_model::copy::headers::ENCRYPTION.to_owned(),
        format!("id=\"{}\"", crate::settings::window::account::ADVANCED_ROW),
        format!(r#"aria-label="Remove {ADDRESS}""#),
    ] {
        from += page[from..]
            .find(&drawn)
            .unwrap_or_else(|| panic!("no {drawn:?} after what comes before it: {page}"));
    }
    assert!(
        !page[from..].contains("ds-form-section"),
        "a section comes after Remove Account…: {page}"
    );
}

#[tokio::test]
async fn remove_asks_then_removes_the_account_and_the_page_is_another_s() {
    let built = work().await;
    let before = account_rows(&crate::ui::fixtures::client(&built.store))
        .await
        .len();
    let file = mail_ui_model::settings::SettingsFile::in_dir(&built.dirs.config);
    let open = ["other@example.test".to_owned(), ADDRESS.to_owned()];
    mail_ui_model::settings::change(&file, |settings| {
        settings.assistants.accounts = open.to_vec();
    })
    .expect("settings");
    let (mut dom, seen) = pushed(&built).await;
    let ask = seen.one("aria-label", &format!("Remove {ADDRESS}"));
    let asked = click(&mut dom, ask).merge(settled(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(&format!("Remove {ADDRESS}?")), "{page}");
    assert!(page.contains("Mail on the server isn’t deleted."), "{page}");
    assert_eq!(
        account_rows(&crate::ui::fixtures::client(&built.store))
            .await
            .len(),
        before,
        "removed unasked"
    );

    // Escape while the question is up stays on the page.
    press(&mut dom, "Escape", INSIDE_THE_SHELL);
    let _ = settled(&mut dom).await;
    assert!(on_account_page(&dioxus_ssr::render(&dom)));

    click(&mut dom, alert_confirm(&asked));
    let gone = format!(r#"aria-label="{ADDRESS}""#);
    let (listed_without, page) = until(&mut dom, |page| {
        !on_account_page(page) && !page.contains(&gone)
    })
    .await;
    let left = account_rows(&crate::ui::fixtures::client(&built.store)).await;
    assert_eq!(left.len(), before - 1);
    assert!(
        left.iter().all(|row| row.address != ADDRESS),
        "{ADDRESS} is still stored"
    );
    assert!(!on_account_page(&page), "still on the page: {page}");
    assert!(listed_without, "a tile still has it: {page}");
    // Added again, it would be closed to assistants.
    assert_eq!(
        mail_ui_model::settings::load(&file).assistants.accounts,
        ["other@example.test"]
    );
}

#[tokio::test]
async fn the_window_opens_on_the_account_s_page_the_main_window_asks_for() {
    let built = work().await;
    let asked = SettingsAsked::default();
    asked.ask(SettingsAt::Account(poh(&built).await, PageId::ACCOUNT));
    crate::ui::fixtures::dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(asked.clone());
    let _ = crate::ui::fixtures::rebuild_into(&mut dom).merge(settled(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("data-page=\"Account\""), "{page}");
    assert!(on_account_page(&page), "not turned to: {page}");
    assert!(page.contains(ADDRESS), "{page}");

    // Asked again while open, after another page was.
    asked.ask(SettingsAt::Page(PageId::GENERAL));
    let (left, page) = until(&mut dom, |page| !on_account_page(page)).await;
    assert!(left, "it did not turn: {page}");
    asked.ask(SettingsAt::Account(poh(&built).await, PageId::ACCOUNT));
    let (turned, page) = until(&mut dom, on_account_page).await;
    assert!(turned, "it did not turn: {page}");
}

#[tokio::test]
async fn the_page_says_how_much_storage_the_server_counts_once_it_has_said() {
    let built = work().await;
    let asked: Arc<Mutex<Vec<AccountId>>> = Arc::default();
    let seams = Seams {
        storage: Arc::new({
            let asked = asked.clone();
            move |_, account| {
                asked.lock().unwrap().push(account);
                Box::pin(async {
                    Ok(Some(Storage {
                        used: 3 << 30,
                        limit: 15 << 30,
                    }))
                })
            }
        }),
    };
    dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(seams);
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    // A page of mailo's asks no server: only an account's own page does.
    assert!(asked.lock().unwrap().is_empty());
    let row = seen.one("aria-label", ADDRESS);
    let seen = seen
        .merge(click(&mut dom, row))
        .merge(settled(&mut dom).await);
    assert!(
        asked.lock().unwrap().is_empty(),
        "asked before Advanced is opened"
    );
    let _ = open_advanced(&mut dom, seen).await;
    let storage = mail_ui_model::copy::fields::account::STORAGE;
    let (shown, page) = until(&mut dom, |page| page.contains(storage)).await;
    assert!(shown, "no storage row: {page}");
    let expected = vec![poh(&built).await];
    assert_eq!(*asked.lock().unwrap(), expected);
    // Under the servers.
    let at = |drawn: &str| {
        page.find(drawn)
            .unwrap_or_else(|| panic!("no {drawn}: {page}"))
    };
    assert!(at(mail_ui_model::copy::fields::account::RECEIVING) < at(storage));
}

/// Another account turned to from Advanced shows its own page, and its server is not asked for what
/// only its Advanced shows.
#[tokio::test]
async fn another_account_turned_to_from_advanced_shows_its_own_page() {
    let built = work().await;
    let rows = account_rows(&crate::ui::fixtures::client(&built.store)).await;
    let other = rows
        .iter()
        .find(|row| row.address != ADDRESS)
        .expect("the fixture has another account");
    let asked: Arc<Mutex<Vec<AccountId>>> = Arc::default();
    let seams = Seams {
        storage: Arc::new({
            let asked = asked.clone();
            move |_, account| {
                asked.lock().unwrap().push(account);
                Box::pin(async { Ok(None) })
            }
        }),
    };
    dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(seams);
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    let row = seen.one("aria-label", ADDRESS);
    let seen = seen
        .merge(click(&mut dom, row))
        .merge(settled(&mut dom).await);
    let seen = open_advanced(&mut dom, seen).await;
    let asks = vec![poh(&built).await];
    assert_eq!(*asked.lock().unwrap(), asks);
    click(&mut dom, seen.one("aria-label", &other.address));
    let its_own = format!(r#"aria-label="Remove {}""#, other.address);
    let (turned, page) = until(&mut dom, |page| page.contains(&its_own)).await;
    assert!(turned, "{page}");
    let _ = settled(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains("Receiving"),
        "Advanced is still drawn: {page}"
    );
    assert_eq!(*asked.lock().unwrap(), asks, "the other's server was asked");
}

/// An account that waits for a sign-in is not asked for its storage: the page would only try the
/// sign-in again.
#[tokio::test]
async fn an_account_waiting_to_sign_in_is_not_asked_for_its_storage() {
    use mail_ui_kit::need::{Need, Needing};
    let built = work().await;
    let asked: Arc<Mutex<Vec<AccountId>>> = Arc::default();
    let seams = Seams {
        storage: Arc::new({
            let asked = asked.clone();
            move |_, account| {
                asked.lock().unwrap().push(account);
                Box::pin(async { Ok(None) })
            }
        }),
    };
    let needing = Needing::default();
    needing.say(vec![(poh(&built).await, Need::SignIn)]);
    dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(seams)
        .with_root_context(needing);
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    let row = seen.one("aria-label", ADDRESS);
    let seen = seen
        .merge(click(&mut dom, row))
        .merge(settled(&mut dom).await);
    let _ = open_advanced(&mut dom, seen).await;
    let (shown, page) = until(&mut dom, |page| page.contains("Receiving")).await;
    assert!(shown, "Advanced is not shown: {page}");
    assert!(
        asked.lock().unwrap().is_empty(),
        "asked a server that needs a sign-in"
    );
}

/// An account whose syncing the person paused is left alone by every connection mailo makes, and
/// the page's ask for its storage is one.
#[tokio::test]
async fn a_paused_account_is_not_asked_for_its_storage() {
    let built = work().await;
    let asked: Arc<Mutex<Vec<AccountId>>> = Arc::default();
    let seams = Seams {
        storage: Arc::new({
            let asked = asked.clone();
            move |_, account| {
                asked.lock().unwrap().push(account);
                Box::pin(async { Ok(None) })
            }
        }),
    };
    crate::ui::fixtures::client(&built.store)
        .stored()
        .set_account_syncing(poh(&built).await, mail_core::client::Syncing::Paused)
        .await
        .unwrap();
    dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(seams);
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    let row = seen.one(
        "aria-label",
        &mail_ui_model::copy::tooltips::paused_account(ADDRESS),
    );
    let seen = seen
        .merge(click(&mut dom, row))
        .merge(settled(&mut dom).await);
    let _ = open_advanced(&mut dom, seen).await;
    let (shown, page) = until(&mut dom, |page| page.contains("Receiving")).await;
    assert!(shown, "Advanced is not shown: {page}");
    assert!(
        asked.lock().unwrap().is_empty(),
        "asked a server of a paused account"
    );
}

/// The page is opened again and again; a server's answer is kept for a while, and a failure is
/// asked again.
#[tokio::test]
async fn a_servers_answer_about_storage_is_kept_and_a_failure_is_not() {
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let account = poh(&built).await;
    let calls = Arc::new(Mutex::new(0usize));
    let ask = |fail_first: bool| -> crate::settings::window::account::ReadStorage {
        let calls = calls.clone();
        Arc::new(move |_, _| {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            let answer = if fail_first && *calls == 1 {
                Err("refused".to_owned())
            } else {
                Ok(Some(Storage {
                    used: 1 << 30,
                    limit: 2 << 30,
                }))
            };
            Box::pin(async move { answer })
        })
    };
    let kept = crate::settings::window::account::remembered(ask(false), Duration::from_secs(60));
    assert!(
        kept(client.clone(), account.clone())
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        kept(client.clone(), account.clone())
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(*calls.lock().unwrap(), 1, "the second look did not ask");

    *calls.lock().unwrap() = 0;
    let forgotten = crate::settings::window::account::remembered(ask(false), Duration::ZERO);
    #[expect(
        clippy::let_underscore_must_use,
        reason = "forgetting twice must not fail the second time; what it returns is not the point"
    )]
    let _ = forgotten(client.clone(), account.clone()).await;
    #[expect(
        clippy::let_underscore_must_use,
        reason = "forgetting twice must not fail the second time; what it returns is not the point"
    )]
    let _ = forgotten(client.clone(), account.clone()).await;
    assert_eq!(
        *calls.lock().unwrap(),
        2,
        "an answer kept for no time is asked again"
    );

    *calls.lock().unwrap() = 0;
    let failing = crate::settings::window::account::remembered(ask(true), Duration::from_secs(60));
    assert!(failing(client.clone(), account.clone()).await.is_err());
    assert!(failing(client, account).await.unwrap().is_some());
    assert_eq!(*calls.lock().unwrap(), 2, "a failure is not kept");
}

/// A server that does not answer is not waited for for good.
#[tokio::test]
async fn a_server_that_does_not_answer_in_time_leaves_storage_unsaid() {
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let account = poh(&built).await;
    let slow: crate::settings::window::account::ReadStorage = Arc::new(|_, _| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(600)).await;
            Ok(Some(Storage { used: 1, limit: 2 }))
        })
    });
    let fast: crate::settings::window::account::ReadStorage =
        Arc::new(|_, _| Box::pin(async { Ok(Some(Storage { used: 1, limit: 2 })) }));
    assert_eq!(
        crate::settings::window::account::asked_within(
            Duration::from_millis(50),
            slow,
            client.clone(),
            account.clone()
        )
        .await,
        None,
        "a slow server is not waited for"
    );
    assert!(
        crate::settings::window::account::asked_within(
            Duration::from_secs(30),
            fast,
            client,
            account
        )
        .await
        .is_some(),
        "a prompt one is heard"
    );
}

#[tokio::test]
async fn without_a_server_to_ask_the_page_says_nothing_of_storage() {
    let built = work().await;
    let (mut dom, _) = advanced(&built).await;
    let _ = settled(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("Receiving"), "{page}");
    assert!(
        !page.contains(mail_ui_model::copy::fields::account::STORAGE),
        "{page}"
    );
}

#[tokio::test]
async fn keep_labels_on_the_server_moves_when_it_is_clicked() {
    use mail_ui_model::copy::fields::account::KEEP_LABELS_ON_THE_SERVER;
    let built = work().await;
    // A server whose labels are keywords is one the switch is offered for.
    let caps = mail_domain::AccountCaps {
        labels: mail_domain::ServerLabels::Keywords,
        ..crate::ui::fixtures::gmail_caps()
    };
    mail_core::client::testing::seed::set_caps(&built.store, &poh(&built).await, &caps).await;
    let (mut dom, seen) = advanced(&built).await;
    let on = |page: &str| {
        let named = format!("aria-label=\"{KEEP_LABELS_ON_THE_SERVER}\"");
        page.split('<')
            .any(|tag| tag.contains(&named) && tag.contains("aria-checked=\"true\""))
    };
    assert!(!on(&dioxus_ssr::render(&dom)), "on before a click");
    // The row carries the switch's name; the switch, drawn in it, is the last to.
    let named = seen.all("aria-label", KEEP_LABELS_ON_THE_SERVER);
    click(&mut dom, *named.last().expect("the switch"));
    let (moved, page) = until(&mut dom, on).await;
    assert!(moved, "{page}");
}

/// An account's switch keeps its address among those whose new mail is not announced, and takes
/// it out again; another account's is left as it was.
#[tokio::test]
async fn an_account_s_notices_are_switched_on_its_own_page() {
    let built = work().await;
    let (mut dom, seen) = pushed(&built).await;
    let muted = || {
        mail_ui_model::settings::load(&mail_ui_model::settings::SettingsFile::in_dir(
            &built.dirs.config,
        ))
        .notifications
        .muted_accounts
    };
    assert_eq!(muted(), Vec::<String>::new());
    // The first account's page was drawn before this one's: the last is the one shown.
    let notify = mail_ui_model::copy::fields::NOTIFY_OF_NEW_MAIL;
    let switch = *seen.all("aria-label", notify).last().expect("the switch");
    let _ = click(&mut dom, switch).merge(settled(&mut dom).await);
    assert_eq!(muted(), [ADDRESS]);
    let _ = click(&mut dom, switch).merge(settled(&mut dom).await);
    assert_eq!(muted(), Vec::<String>::new());
}

/// An account is closed to assistants until its own switch opens it, and the switch closes it again.
#[tokio::test]
async fn an_account_is_opened_to_assistants_on_its_own_page() {
    let built = work().await;
    let (mut dom, seen) = pushed(&built).await;
    let open = || {
        mail_ui_model::settings::load(&mail_ui_model::settings::SettingsFile::in_dir(
            &built.dirs.config,
        ))
        .assistants
        .accounts
    };
    assert_eq!(open(), Vec::<String>::new());
    let assisted = mail_ui_model::copy::fields::OPEN_TO_ASSISTANTS;
    let switch = *seen.all("aria-label", assisted).last().expect("the switch");
    let _ = click(&mut dom, switch).merge(settled(&mut dom).await);
    assert_eq!(open(), [ADDRESS]);
    let _ = click(&mut dom, switch).merge(settled(&mut dom).await);
    assert_eq!(open(), Vec::<String>::new());
}
