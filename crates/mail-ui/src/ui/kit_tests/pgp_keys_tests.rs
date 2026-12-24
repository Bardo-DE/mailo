//! The keys Settings lists, as drawn on an account's page then on Other Keys: the user's keys
//! first, and the two acts that cannot be undone each asked again, in the UI kit's alert, before
//! anything happens.

use crate::ui::fixtures::settle_until;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use dioxus::prelude::*;
use dioxus_core::VirtualDom;
use email_crypto::openpgp::Fingerprint;
use mail_core::client::testing::Store;
use mail_domain::signing::{SigningKeyId, SigningKeyRef};
use mail_domain::*;

use super::pgp_tests::{own_key, seams_with, someone_elses};
use crate::ui::fixtures::{
    Seen, click, dispatching, drain_seen, later, rebuild_settled, right_click, seeded,
};
use mail_ui_kit::pgp::keys::{KeysPage, Whose, ordered};
use mail_ui_kit::pgp::short;

/// The page inside a the UI kit root, as the Settings window has it: its alerts and sheets float in
/// the root's overlay.
#[component]
fn Page() -> Element {
    rsx! {
        ui_components::prelude::Ds { appearance: ui_components::prelude::Appearance::default(), material: ui_components::prelude::Material::Window,
            ui_components::prelude::Form {
                KeysPage { whose: Whose::Account(super::pgp_tests::ME.to_owned()) }
                KeysPage { whose: Whose::Others }
            }
        }
    }
}

pub(super) async fn sheet(
    store: &Arc<Store>,
    seams: mail_ui_kit::pgp::Seams,
) -> (VirtualDom, Seen) {
    dispatching();
    let mut dom = VirtualDom::new(Page)
        .with_root_context(crate::ui::fixtures::client(store))
        .with_root_context(seams);
    let seen = rebuild_settled(&mut dom).await;
    let seen = seen.merge(drain_seen(&mut dom));
    (dom, seen)
}

/// Open the ⋯ menu of the row whose short id is `id` and pick `name` from it: what the renders
/// after the pick set, its alert or sheet among them. the UI kit's menu floats in the root's overlay,
/// drawn a render or two after the press that asks for it.
pub(super) async fn pick(dom: &mut VirtualDom, seen: &Seen, id: &str, name: &str) -> Seen {
    let mut opened = click(dom, seen.one("aria-label", &format!("Actions for {id}")));
    for _ in 0..8 {
        opened = opened.merge(drain_seen(dom));
    }
    let markup = dioxus_ssr::render(dom);
    let rows: Vec<&str> = markup.split("class=\"ds-menu-item\"").skip(1).collect();
    let at = rows
        .iter()
        .position(|row| {
            row.split("class=\"ds-menu-item")
                .next()
                .is_some_and(|row| row.contains(&format!(">{name}<")))
        })
        .unwrap_or_else(|| panic!("the menu of {id} has no {name:?}: {markup}"));
    let item = opened.fixed("class", "ds-menu-item")[at];
    // The menu blinks the picked row before it closes and hands the pick on.
    click(dom, item).merge(later(dom).await)
}

/// The alert's button that answers `answers` ("return" for its default, "escape" for a Cancel
/// that is not), or its destructive one for `None`: the UI kit's alert names its buttons by their
/// words, which a render's attributes do not carry.
pub(super) fn alert_button(asked: &Seen, answers: Option<&str>) -> dioxus_core::ElementId {
    let found = match answers {
        Some(answers) => asked.all("data-answers", answers),
        None => asked.all("data-role", "destructive"),
    };
    *found.last().expect("the alert has that button")
}

/// The most a job on the sheet's blocking thread may take before a test gives up. Importing an
/// S/MIME identity file derives its key from the password, which on an unoptimized build under a
/// loaded machine takes seconds: generous against that, and a job that never ends still fails.
const SETTLE_BOUND: Duration = Duration::from_secs(60);

/// Whether the page is running a job: its import button, always drawn, is disabled while one
/// runs (`KeysPage`'s `busy`).
fn working(dom: &VirtualDom) -> bool {
    let markup = dioxus_ssr::render(dom);
    let label = markup
        .find("aria-label=\"Import from a file…\"")
        .expect("the page's import button is drawn");
    let start = markup[..label].rfind('<').unwrap_or(0);
    let end = label + markup[label..].find('>').unwrap_or(markup.len() - label);
    markup[start..end].contains("aria-disabled=\"true\"")
}

/// Let the sheet's job on its blocking thread land and redraw: until the sheet is no longer
/// working and nothing more is pending, for at most [`SETTLE_BOUND`] (the UI kit's `settle_until`,
/// for a `VirtualDom`). A job's thread wakes nothing while it runs, so a quiet spell alone does
/// not mean it is done. Panics with the markup if it is still working at the bound.
pub(super) async fn settle(dom: &mut VirtualDom, seen: &mut Seen) {
    let quiet = Duration::from_millis(100);
    settle_until(dom, seen, quiet, SETTLE_BOUND, |dom| !working(dom)).await;
}

fn key(fingerprint: u8, secret: SecretHeld) -> PgpKey {
    PgpKey {
        fingerprint: Fingerprint::V4([fingerprint; 20]),
        key_ids: vec![],
        user_ids: vec![format!("key {fingerprint}")],
        emails: vec![],
        key: vec![],
        source: KeySource::Imported,
        first_seen: jiff::Timestamp::now(),
        last_seen: jiff::Timestamp::now(),
        trust: KeyTrust::Unverified,
        created: None,
        expires: None,
        secret,
    }
}

/// A store with a key of the user's own and bea's public key, and the keyring holding the first.
async fn two_keys() -> (
    Arc<Store>,
    tempfile::TempDir,
    mail_core::client::Vault,
    PgpKey,
    PgpKey,
) {
    let (store, dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let bea = someone_elses("bea@example.test", 71);
    let armored = bea.public().to_armored_string().unwrap();
    let theirs = mail_core::client::testing::core::pgp::keys::import(
        &store,
        &secrets,
        armored.as_bytes(),
        // The store keeps a moment to the millisecond, so the key handed back is the one read.
        jiff::Timestamp::from_millisecond(jiff::Timestamp::now().as_millisecond()).unwrap(),
    )
    .await
    .unwrap()
    .remove(0)
    .key;
    let mine = own_key(&store, &secrets).await;
    (store, dir, secrets, mine, theirs)
}

fn held(secrets: &mail_core::client::Vault, key: &PgpKey) -> bool {
    secrets
        .signing_key(&SigningKeyRef {
            account: crate::ui::fixtures::acct_account(),
            key: SigningKeyId::OpenPgp(key.fingerprint),
        })
        .is_ok()
}

#[test]
fn the_users_own_keys_come_first() {
    let listed = ordered(vec![
        key(1, SecretHeld::Absent),
        key(2, SecretHeld::Held),
        key(3, SecretHeld::Absent),
        key(4, SecretHeld::Held),
    ]);
    let order: Vec<u8> = listed.iter().map(|k| k.fingerprint.as_bytes()[0]).collect();
    assert_eq!(order, [2, 4, 1, 3]);
}

#[tokio::test]
async fn the_page_lists_own_keys_first_with_what_is_known_of_each() {
    let (store, _dir, secrets, mine, theirs) = two_keys().await;
    let (dom, _) = sheet(&store, seams_with(secrets)).await;
    let page = dioxus_ssr::render(&dom);
    let at_mine = page.find(&short(mine.fingerprint)).unwrap();
    let at_theirs = page.find(&short(theirs.fingerprint)).unwrap();
    assert!(at_mine < at_theirs, "{page}");
    assert!(page.contains("secret key held here"), "{page}");
    assert!(page.contains("data-mine=\"yes\""), "{page}");
    assert!(page.contains("Them &#60;bea@example.test&#62;"), "{page}");
    // Me has a key, so nothing is offered to make one.
    assert!(!page.contains("Make a key for"), "{page}");
}

/// The titles of the menu drawn now, in order: each item's words, its markup left out.
fn menu_titles(dom: &VirtualDom) -> Vec<String> {
    let markup = dioxus_ssr::render(dom);
    markup
        .split("class=\"ds-menu-item\"")
        .skip(1)
        .map(|row| {
            let row = row.split("</li>").next().unwrap_or(row);
            let mut words = String::new();
            let mut inside = true;
            for c in row.chars() {
                match c {
                    '<' => inside = true,
                    '>' => inside = false,
                    c if !inside => words.push(c),
                    _ => {}
                }
            }
            words.trim().to_owned()
        })
        .collect()
}

/// A key's row holds one control, its ⋯, and its acts are a menu: under the ⋯, or at the pointer
/// for a right click anywhere on the row. Export is offered only for a key whose secret half is
/// here, and Mark as Verified only for one not verified.
#[tokio::test]
async fn a_keys_acts_are_one_menu_under_its_more_button_or_a_right_click() {
    let (store, _dir, secrets, mine, _) = two_keys().await;
    let (mut dom, seen) = sheet(&store, seams_with(secrets.clone())).await;
    let page = dioxus_ssr::render(&dom);
    for gone in ["Copy public", "Save public", "Export secret"] {
        assert!(
            !page.contains(gone),
            "a key's row still draws {gone}: {page}"
        );
    }

    let _ = click(
        &mut dom,
        seen.one(
            "aria-label",
            &format!("Actions for {}", short(mine.fingerprint)),
        ),
    );
    let _ = later(&mut dom).await;
    let own = menu_titles(&dom);
    assert!(
        own.contains(&mail_ui_model::copy::menus::EXPORT_SECRET_KEY.to_owned()),
        "{own:?}"
    );
    assert_eq!(
        own.first().map(String::as_str),
        Some(mail_ui_model::copy::menus::COPY_PUBLIC_KEY),
        "{own:?}"
    );
    assert_eq!(
        own.last().map(String::as_str),
        Some(mail_ui_model::copy::menus::DELETE),
        "{own:?}"
    );

    // Another key's, by a right click on its row, in a window of its own.
    let (mut dom, seen) = sheet(&store, seams_with(secrets)).await;
    let _ = right_click(&mut dom, seen.one("data-mine", "no"));
    let _ = later(&mut dom).await;
    let other = menu_titles(&dom);
    assert!(
        !other.contains(&mail_ui_model::copy::menus::EXPORT_SECRET_KEY.to_owned()),
        "{other:?}"
    );
    assert!(
        other.contains(&mail_ui_model::copy::menus::MARK_VERIFIED.to_owned()),
        "{other:?}"
    );
}

#[tokio::test]
async fn deleting_a_key_with_its_secret_is_asked_again_first() {
    let (store, _dir, secrets, mine, _) = two_keys().await;
    let (mut dom, seen) = sheet(&store, seams_with(secrets.clone())).await;
    let id = short(mine.fingerprint);

    let mut asked = pick(&mut dom, &seen, &id, mail_ui_model::copy::menus::DELETE).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("can’t be undone"), "{page}");
    assert!(
        crate::ui::fixtures::client(&store)
            .stored()
            .pgp_key(mine.fingerprint)
            .await
            .unwrap()
            .is_some(),
        "deleted before the answer"
    );
    assert!(held(&secrets, &mine));

    // Cancel, the alert's default, keeps it.
    click(&mut dom, alert_button(&asked, Some("return")));
    let _ = drain_seen(&mut dom);
    assert!(!dioxus_ssr::render(&dom).contains("can’t be undone"));
    assert!(held(&secrets, &mine));

    asked = pick(&mut dom, &seen, &id, mail_ui_model::copy::menus::DELETE).await;
    let mut done = click(&mut dom, alert_button(&asked, None));
    settle(&mut dom, &mut done).await;
    assert!(
        crate::ui::fixtures::client(&store)
            .stored()
            .pgp_key(mine.fingerprint)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !held(&secrets, &mine),
        "the secret half is still in the keyring"
    );
    let page = dioxus_ssr::render(&dom);
    // With its key gone, the address may have one made again.
    assert!(page.contains("Make a key for me@example.test"), "{page}");
}

#[tokio::test]
async fn a_key_without_a_secret_is_deleted_at_once() {
    let (store, _dir, secrets, _, theirs) = two_keys().await;
    let (mut dom, seen) = sheet(&store, seams_with(secrets)).await;
    let mut done = pick(
        &mut dom,
        &seen,
        &short(theirs.fingerprint),
        mail_ui_model::copy::menus::DELETE,
    )
    .await;
    settle(&mut dom, &mut done).await;
    assert!(
        crate::ui::fixtures::client(&store)
            .stored()
            .pgp_key(theirs.fingerprint)
            .await
            .unwrap()
            .is_none()
    );
    // The toast's Undo puts the key back whole.
    mail_ui_kit::motion::Restore::Key(theirs.clone())
        .put_back(&crate::ui::fixtures::client(&store))
        .await
        .unwrap();
    assert_eq!(
        crate::ui::fixtures::client(&store)
            .stored()
            .pgp_key(theirs.fingerprint)
            .await
            .unwrap(),
        Some(theirs)
    );
}

#[tokio::test]
async fn exporting_the_secret_key_is_asked_again_and_only_then_written() {
    let (store, dir, secrets, mine, _) = two_keys().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let out: PathBuf = dir.path().join("secret.asc");
    let mut seams = seams_with(secrets);
    seams.save = {
        let calls = calls.clone();
        let out = out.clone();
        Arc::new(move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            Some(out.clone())
        })
    };
    let (mut dom, seen) = sheet(&store, seams).await;
    let id = short(mine.fingerprint);

    let asked = pick(
        &mut dom,
        &seen,
        &id,
        mail_ui_model::copy::menus::EXPORT_SECRET_KEY,
    )
    .await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("Anyone with this file can read your mail"),
        "{page}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "asked where to save before the answer"
    );
    assert!(!out.exists());

    let mut done = click(&mut dom, alert_button(&asked, Some("return")));
    settle(&mut dom, &mut done).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(written.contains("PRIVATE KEY"), "{written}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "a secret key readable by others");
    }
}

#[tokio::test]
async fn generate_verify_and_import_go_through_the_keyring_handed_in() {
    let (store, dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let bea = someone_elses("bea@example.test", 72);
    let file = dir.path().join("bea.asc");
    std::fs::write(&file, bea.public().to_armored_string().unwrap()).unwrap();
    let mut seams = seams_with(secrets.clone());
    seams.pick = Arc::new(move || Some(file.clone()));
    let (mut dom, seen) = sheet(&store, seams).await;

    let mut made = click(
        &mut dom,
        seen.one("aria-label", "Make a key for me@example.test"),
    );
    settle(&mut dom, &mut made).await;
    let mine = mail_core::client::testing::core::pgp::own_key(&store, "me@example.test")
        .await
        .unwrap()
        .unwrap();
    assert!(held(&secrets, &mine));

    // Someone else's key, from Other Keys' Import: the second page's.
    let mut imported = click(&mut dom, seen.all("aria-label", "Import from a file…")[1]);
    settle(&mut dom, &mut imported).await;
    let theirs = crate::ui::fixtures::client(&store)
        .stored()
        .pgp_key(bea.fingerprint())
        .await
        .unwrap()
        .unwrap();

    let all = seen.merge(made).merge(imported);
    let mut verified = pick(
        &mut dom,
        &all,
        &short(theirs.fingerprint),
        mail_ui_model::copy::menus::MARK_VERIFIED,
    )
    .await;
    settle(&mut dom, &mut verified).await;
    assert_eq!(
        crate::ui::fixtures::client(&store)
            .stored()
            .pgp_key(bea.fingerprint())
            .await
            .unwrap()
            .unwrap()
            .trust,
        KeyTrust::Verified
    );
}

/// The keys page asking whether to delete a key, for the style lint in `style::tests`.
pub(in crate::ui) async fn drawn_states() -> String {
    let (store, _dir, secrets, mine, _) = two_keys().await;
    let (mut dom, seen) = sheet(&store, seams_with(secrets)).await;
    pick(
        &mut dom,
        &seen,
        &short(mine.fingerprint),
        mail_ui_model::copy::menus::DELETE,
    )
    .await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("class=\"ds-alert"), "{page}");
    page
}
