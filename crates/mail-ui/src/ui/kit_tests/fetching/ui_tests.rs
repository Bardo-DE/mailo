//! What the window says of the links behind it: the placeholder rows while the first mail
//! comes, the dialog when an account must sign in again, and the sidebar's sync mark, busy while
//! a pass runs and warning when one failed. Passes are the test's own (see `tests`).

use super::tests::{
    Ending, Script, account, acct_account, finished, link, passer, refused, unreachable, window,
};
use crate::ui::fixtures::{Seen, click, settle_quiet, settle_quiet_seen};
use dioxus::prelude::{VirtualDom, consume_context};
use mail_core::client::testing::core::fetch::{Link, Trigger};
use std::sync::atomic::Ordering;

/// The opening tag of the element that carries `needle`.
fn tag_with<'a>(page: &'a str, needle: &str) -> &'a str {
    let at = page
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} is not on the page: {page}"));
    let start = page[..at].rfind('<').unwrap_or(0);
    let end = at + page[at..].find('>').unwrap_or(0);
    &page[start..=end]
}

#[tokio::test]
async fn a_new_account_with_no_mail_shows_placeholder_rows_and_no_caption() {
    let (store, _dir) = account(false).await;
    let (passer, _script) = passer();
    let (mut dom, _seen) = window(store, passer).await;
    assert_eq!(link(&dom), Link::Fresh);
    settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.matches("data-outline=\"row\"").count() >= 8,
        "no placeholder rows: {page}"
    );
    // The rows alone: the window opens with no words over the list.
    assert!(
        !page.contains("Downloading your mail"),
        "a caption over the rows: {page}"
    );
    assert!(
        !page.contains("Couldn\u{2019}t load"),
        "a first fetch is not a failure: {page}"
    );
}

/// A window whose one account ended its first manual pass with `ending`, and what it drew.
async fn after_a_pass(ending: Ending) -> (VirtualDom, Seen, Script, tempfile::TempDir) {
    let (store, dir) = account(true).await;
    let (passer, script) = passer();
    let (mut dom, _seen) = window(store, passer).await;
    super::tests::fetching(&dom).sync_all(Trigger::Manual);
    settle_quiet(&mut dom).await;
    script.release.lock().unwrap().send(ending).unwrap();
    let seen = settle_quiet_seen(&mut dom).await;
    (dom, seen, script, dir)
}

/// An account that must sign in again is asked about once, in a dialog, with no banner over the
/// messages. Later puts the question off for good; Sign In, in the dialog and in the pane that has
/// nothing to list, asks for the Add Account window with the address typed in.
#[tokio::test]
async fn a_refused_account_is_asked_about_once_and_signs_in_from_the_dialog_or_the_pane() {
    let (mut dom, seen, _script, _dir) = after_a_pass(refused).await;
    assert!(matches!(link(&dom), Link::NeedsSignIn { .. }));
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains(r#"class="ds-inline-banner"#),
        "a banner is back: {page}"
    );
    assert!(
        page.contains("Sign in to me@nowhere.example again?"),
        "no dialog: {page}"
    );
    assert!(
        page.contains("New mail stops arriving until you do."),
        "{page}"
    );
    // Nothing can be loaded, and the pane says so with a Sign In of its own.
    assert!(page.contains("Couldn\u{2019}t load this mailbox"), "{page}");
    assert!(
        page.contains("Sign in to me@nowhere.example again to load mail."),
        "{page}"
    );
    assert!(!page.contains("Connection Doctor"), "{page}");

    // Sign In asks for the Add Account window, with the account's address typed in.
    click(
        &mut dom,
        seen.one("aria-label", "Sign In to me@nowhere.example"),
    );
    settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(!page.contains("again?"), "asked after Sign In: {page}");
    let ask = crate::ui::add_account::Ask {
        address: Some("me@nowhere.example".to_owned()),
        provider: None,
        // Signed in again, it stays in the Spaces it was in, and joins no other.
        join: crate::ui::add_account::Join::Nowhere,
    };
    let asked_for = |dom: &VirtualDom| {
        dom.in_scope(
            crate::ui::fixtures::opened(),
            consume_context::<super::tests::Asked>,
        )
        .0
        .lock()
        .unwrap()
        .clone()
    };
    assert_eq!(
        asked_for(&dom),
        std::slice::from_ref(&ask),
        "the dialog's Sign In"
    );

    // The pane's Sign In is the same.
    click(&mut dom, seen.one("data-sign-in", "mailbox"));
    settle_quiet(&mut dom).await;
    assert_eq!(asked_for(&dom), [ask.clone(), ask], "the pane's Sign In");

    // Later, in another window, puts the question off: it is not asked again.
    let (mut dom, seen, _script, _dir) = after_a_pass(refused).await;
    click(&mut dom, seen.one("data-answer", "later"));
    let seen = seen.merge(settle_quiet_seen(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    assert!(!page.contains("again?"), "asked after Later: {page}");

    // The sidebar foot's mark is the way back: it says so, and a press asks again.
    click(
        &mut dom,
        seen.one("aria-label", mail_ui_model::copy::aria::SIGN_IN_AGAIN),
    );
    settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("again?"),
        "the mark did not ask again: {page}"
    );
}

#[tokio::test]
async fn the_sync_button_is_busy_while_a_pass_runs_and_not_after() {
    let (store, _dir) = account(true).await;
    let (passer, script) = passer();
    let (mut dom, seen) = window(store, passer).await;
    let button = &format!("aria-label=\"{}\"", mail_ui_model::copy::aria::SYNC_NOW);
    let page = dioxus_ssr::render(&dom);
    assert!(
        !tag_with(&page, button).contains(r#"aria-busy="true""#),
        "busy before anything ran"
    );

    click(
        &mut dom,
        seen.one("aria-label", mail_ui_model::copy::aria::SYNC_NOW),
    );
    settle_quiet(&mut dom).await;
    assert_eq!(script.runs.load(Ordering::SeqCst), 1);
    let page = dioxus_ssr::render(&dom);
    assert!(
        tag_with(&page, button).contains(r#"aria-busy="true""#),
        "not busy while a pass runs: {}",
        tag_with(&page, button)
    );
    assert!(page.contains("Downloading 3 of 10"));
    // The bar over the list is the first sync's; after it, a pass is the sync mark's to say.
    assert!(
        !page.contains("class=\"list-progress"),
        "a bar over a list that has its mail"
    );

    script.release.lock().unwrap().send(finished).unwrap();
    settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        !tag_with(&page, button).contains(r#"aria-busy="true""#),
        "still busy after the pass ended"
    );
}

/// An account removed in the Settings window, which moves the store, leaves this window's links.
#[tokio::test]
async fn an_account_removed_in_settings_leaves_the_links() {
    let (store, _dir) = account(true).await;
    let (passer, script) = passer();
    crate::ui::fixtures::dispatching();
    let mut dom = VirtualDom::new(crate::ui::app::App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(passer);
    let _ = crate::ui::fixtures::rebuild_settled(&mut dom).await;
    super::tests::fetching(&dom).sync_all(Trigger::Manual);
    settle_quiet(&mut dom).await;
    script.release.lock().unwrap().send(unreachable).unwrap();
    settle_quiet_seen(&mut dom).await;

    let account = acct_account();
    let secrets = mail_core::client::Vault::in_memory();
    mail_core::client::testing::core::account::remove(&store, &secrets, account)
        .await
        .unwrap_or_else(|why| panic!("{why:?}"));
    settle_quiet_seen(&mut dom).await;
    let links = dom.in_scope(crate::ui::fixtures::opened(), || {
        super::tests::fetching(&dom).all_links()
    });
    assert!(links.is_empty(), "its link is still running: {links:?}");
}

/// Sync pressed while a pass runs starts no second one, and says so: a press that does nothing
/// visible reads as a broken button, which is what a pass stuck on a silent server looked like.
#[tokio::test]
async fn sync_while_a_pass_runs_says_it_is_already_checking() {
    let (store, _dir) = account(true).await;
    let (passer, script) = passer();
    let (mut dom, _seen) = window(store, passer).await;
    super::tests::fetching(&dom).sync_all(Trigger::Manual);
    settle_quiet(&mut dom).await;
    assert!(link(&dom).is_busy(), "no pass running: {:?}", link(&dom));
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains(mail_ui_kit::fetching::ALREADY_SYNCING),
        "said unasked"
    );

    dom.in_scope(crate::ui::fixtures::opened(), || {
        mail_ui_kit::fetching::sync_now(&mail_ui_kit::view::Shell::default());
    });
    // The toast is the UI kit's, and its host lays it out a frame after the push.
    let mut page = String::new();
    for _ in 0..8 {
        settle_quiet(&mut dom).await;
        page = dioxus_ssr::render(&dom);
        if page.contains(mail_ui_kit::fetching::ALREADY_SYNCING) {
            break;
        }
    }
    assert!(
        page.contains(mail_ui_kit::fetching::ALREADY_SYNCING),
        "the press said nothing: {page}"
    );
    assert_eq!(
        script.runs.load(Ordering::SeqCst),
        1,
        "a second pass was started"
    );
}

/// The account is tried again when its sign-in has been kept, and not when the store merely
/// moves; refused again after that, the question says signing in did not help.
#[tokio::test]
async fn a_kept_sign_in_is_tried_and_a_second_refusal_says_it_did_not_help() {
    const DID_NOT_HELP: &str = mail_ui_model::copy::errors::SIGN_IN_DID_NOT_HELP;
    let (store, _dir) = account(true).await;
    let (passer, script) = passer();
    let needing = mail_ui_kit::need::Needing::default();
    crate::ui::fixtures::dispatching();
    let mut dom = VirtualDom::new(crate::ui::app::App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(passer)
        .with_root_context(super::tests::left_alone())
        .with_root_context(crate::ui::add_account::AddAccountWindows(
            std::sync::Arc::new(super::tests::Asked::default()),
        ))
        .with_root_context(needing.clone());
    let _ = crate::ui::fixtures::rebuild_settled(&mut dom).await;
    super::tests::fetching(&dom).sync_all(Trigger::Manual);
    settle_quiet(&mut dom).await;
    script.release.lock().unwrap().send(refused).unwrap();
    let seen = settle_quiet_seen(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains(DID_NOT_HELP),
        "said before a sign-in: {page}"
    );

    click(
        &mut dom,
        seen.one("aria-label", "Sign In to me@nowhere.example"),
    );
    settle_quiet(&mut dom).await;
    // Another change to the store, as another account's sync makes, is not a sign-in.
    crate::ui::fixtures::client(&store)
        .stored()
        .set_account_description(acct_account(), Some("Work"))
        .await
        .unwrap();
    settle_quiet_seen(&mut dom).await;
    assert_eq!(script.runs.load(Ordering::SeqCst), 1, "tried too early");

    needing.signed_in(acct_account());
    settle_quiet(&mut dom).await;
    assert_eq!(script.runs.load(Ordering::SeqCst), 2, "not tried");
    script.release.lock().unwrap().send(refused).unwrap();
    let mut page = String::new();
    for _ in 0..8 {
        settle_quiet_seen(&mut dom).await;
        page = dioxus_ssr::render(&dom);
        if page.contains(DID_NOT_HELP) {
            break;
        }
    }
    assert!(page.contains(DID_NOT_HELP), "asked as if anew: {page}");
}
