//! OpenPGP from the composer: ⋯ › Security and the Security row write the draft, what stands in the way is said in the
//! warning bar before anything is queued, and a locked key is asked for there.

use email_crypto::openpgp::Fingerprint;
use mail_core::client::testing::Store;
use rand::SeedableRng;

use super::*;
use crate::compose::composer::page::Float;
use crate::compose::composer::protection::{Protection, items, pick};
use crate::compose::composer::seal::SealBar;
use crate::ui::fixtures::{Seen, acct_account, click, rebuild_into, seeded, type_into};
use mail_core::client::testing::SqliteStore;
use std::sync::Arc;

thread_local! {
    /// The Settings windows the page last drawn asked for: the composer's bar sends a key to
    /// make to the sending account's page in Settings.
    static ASKED: std::cell::RefCell<Arc<crate::ui::settings_tests::window::Asked>> =
        std::cell::RefCell::new(Arc::default());
}

fn far() -> jiff::Timestamp {
    jiff::Timestamp::now() + jiff::SignedDuration::from_hours(8760)
}

fn queued(store: &SqliteStore) -> Vec<Vec<u8>> {
    store
        .outbox_due(acct_account(), far())
        .unwrap()
        .into_iter()
        .filter_map(|entry| match entry.op {
            ProtoOp::Submit { raw, .. } => store.blobs().get(raw).ok(),
            _ => None,
        })
        .collect()
}

/// A draft to dana that asks for `openpgp`, stored.
fn asking(store: &SqliteStore, openpgp: Option<Mode>) -> Draft {
    let to = [Address {
        name: Some("Dana Whitfield".to_owned()),
        email: "dana@example.test".parse().unwrap(),
    }];
    let mut draft = mail_core::client::testing::core::compose::draft_new(
        store,
        acct_account(),
        &to,
        "Plans",
        "see you there",
        jiff::Timestamp::now(),
    )
    .unwrap();
    draft.openpgp = openpgp;
    mail_core::client::testing::core::compose::save(store, &draft).unwrap();
    draft
}

/// The page for `draft`, with `secrets` as the window's keyring.
fn window(
    store: Arc<SqliteStore>,
    draft: Draft,
    secrets: mail_core::client::Vault,
) -> (Window, Seen) {
    window_with(
        store,
        draft,
        crate::ui::kit_tests::pgp_tests::seams_with(secrets),
    )
}

fn window_with(
    store: Arc<SqliteStore>,
    draft: Draft,
    seams: mail_ui_kit::pgp::Seams,
) -> (Window, Seen) {
    crate::ui::fixtures::dispatching();
    let mut dom = VirtualDom::new_with_props(PageHarness, PageHarnessProps { draft })
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(seams)
        .with_root_context(mail_ui_kit::settings_at::SettingsWindows(ASKED.with(
            |asked| {
                let fresh = Arc::new(crate::ui::settings_tests::window::Asked::default());
                *asked.borrow_mut() = fresh.clone();
                fresh
            },
        )));
    let seen = rebuild_into(&mut dom);
    let desk = DESK.with(Cell::get).unwrap();
    let shell = SHELL.with(Cell::get).unwrap();
    (Window { dom, desk, shell }, seen)
}

/// The element last drawn with `name` = `value`: a bar drawn again has new elements.
fn last(seen: &Seen, name: &str, value: &str) -> dioxus_core::ElementId {
    *seen
        .all(name, value)
        .last()
        .unwrap_or_else(|| panic!("nothing drawn with {name}={value:?}"))
}

/// Let the page's tasks run until `done` holds of its markup, or fifteen seconds pass.
async fn until(window: &mut Window, seen: &mut Seen, done: impl Fn(&str) -> bool) -> String {
    let give_up = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let page = dioxus_ssr::render(&window.dom);
        if done(&page) || tokio::time::Instant::now() > give_up {
            return page;
        }
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            window.dom.wait_for_work(),
        )
        .await;
        window.dom.render_immediate(seen);
    }
}

#[test]
fn the_row_writes_the_drafts_openpgp() {
    let mut page = page_of("");
    assert_eq!(page.protection, Protection::None);
    let names: Vec<(Option<String>, String)> = items(page.protection)
        .into_iter()
        .map(|item| (item.group, item.name))
        .collect();
    let pgp = Some("OpenPGP".to_owned());
    let smime = Some("S/MIME".to_owned());
    assert_eq!(
        names,
        [
            (None, "None".to_owned()),
            (pgp.clone(), "Sign".to_owned()),
            (pgp.clone(), "Encrypt".to_owned()),
            (pgp, "Sign and Encrypt".to_owned()),
            (smime.clone(), "Sign".to_owned()),
            (smime.clone(), "Encrypt".to_owned()),
            (smime, "Sign and Encrypt".to_owned()),
        ]
    );
    page.float = Float::Protection;
    pick(&mut page, "pgp-sign-encrypt");
    assert_eq!(page.protection, Protection::OpenPgp(Mode::SignAndEncrypt));
    assert_eq!(page.float, Float::Closed);
    assert_eq!(page.saved, crate::compose::composer::page::Saved::Dirty);
    assert_eq!(
        page.apply_to(&draft_of(""), at(1)).openpgp,
        Some(Mode::SignAndEncrypt)
    );
    // Opened again, the page asks what the draft asks.
    let mut draft = draft_of("");
    draft.openpgp = Some(Mode::Sign);
    assert_eq!(
        Page::of(&draft, Vec::new(), Vec::new()).protection,
        Protection::OpenPgp(Mode::Sign)
    );
}

#[tokio::test]
async fn security_is_chosen_from_the_more_menu_and_drawn_only_while_set() {
    let (store, _dir) = seeded();
    let draft = asking(&store, None);
    let (mut window, _seen) = window(
        store.clone(),
        draft.clone(),
        mail_core::client::Vault::in_memory(),
    );
    let markup = window.render();
    assert!(!markup.contains("data-row=\"security\""), "{markup}");
    let mut page = window.page();
    window.dom.in_runtime(|| page.write().float = Float::More);
    let markup = window.render();
    assert!(
        markup.contains(mail_ui_model::copy::menus::SECURITY),
        "⋯ has no Security:\n{markup}"
    );
    window.dom.in_runtime(|| {
        let act = crate::compose::composer::foot::pick_more(&mut page.write(), "security:pgp-sign");
        assert_eq!(act, crate::compose::composer::foot::More::Done);
    });
    let markup = window.render();
    assert!(markup.contains("data-row=\"security\""), "{markup}");
    window.dom.in_runtime(|| {
        crate::compose::composer::life::save(
            &crate::ui::fixtures::client(&store),
            &mut page.write(),
            jiff::Timestamp::now(),
        )
        .unwrap();
    });
    assert_eq!(store.draft(draft.id).unwrap().openpgp, Some(Mode::Sign));
    // The row's menu sets it back to None, and the row goes.
    window.dom.in_runtime(|| pick(&mut page.write(), "none"));
    let markup = window.render();
    assert!(!markup.contains("data-row=\"security\""), "{markup}");
}

#[tokio::test]
async fn no_key_for_a_recipient_names_them_and_holds_the_send_until_a_choice() {
    let (store, _dir) = seeded();
    let secrets = mail_core::client::Vault::in_memory();
    mail_core::client::testing::core::pgp::keys::generate(
        &store,
        &secrets,
        "me@example.test",
        jiff::Timestamp::now(),
    )
    .unwrap();
    let draft = asking(&store, Some(Mode::Encrypt));
    let (mut window, seen) = window(store.clone(), draft.clone(), secrets);

    let mut after = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let markup = window.render();
    assert!(
        markup.contains("No OpenPGP key for dana@example.test"),
        "{markup}"
    );
    assert!(markup.contains("class=\"ds-inline-banner\""), "{markup}");
    assert!(markup.contains("Look up keys"), "{markup}");
    assert!(queued(&store).is_empty(), "sent without a key");

    // Send again: still held.
    after = after.merge(click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    ));
    assert!(queued(&store).is_empty(), "the second press sent it");
    assert!(
        window
            .render()
            .contains("No OpenPGP key for dana@example.test")
    );

    // Looking the key up asks the seam, which here finds nothing, and says so.
    let mut looked = click(&mut window.dom, last(&after, "aria-label", "Look up keys"));
    let markup = until(&mut window, &mut looked, |page| {
        page.contains("Could not ask about dana@example.test")
    })
    .await;
    assert!(
        markup.contains("Could not ask about dana@example.test: no lookups in tests."),
        "{markup}"
    );
    // Still no key: the bar still names them.
    assert!(
        markup.contains("No OpenPGP key for dana@example.test"),
        "{markup}"
    );
    assert!(queued(&store).is_empty());

    let all = after.merge(looked);
    click(
        &mut window.dom,
        last(&all, "aria-label", "Send without encryption"),
    );
    let sent = queued(&store);
    assert_eq!(sent.len(), 1, "send without encryption did not send");
    let text = String::from_utf8_lossy(&sent[0]);
    assert!(!text.contains("multipart/encrypted"), "{text}");
    assert!(text.contains("see you there"), "{text}");
    assert_eq!(store.draft(draft.id).unwrap().openpgp, None);
}

#[tokio::test]
async fn a_key_found_by_looking_up_clears_the_bar_and_the_send_goes_encrypted() {
    let (store, _dir) = seeded();
    let secrets = mail_core::client::Vault::in_memory();
    mail_core::client::testing::core::pgp::keys::generate(
        &store,
        &secrets,
        "me@example.test",
        jiff::Timestamp::now(),
    )
    .unwrap();
    let dana = crate::ui::kit_tests::pgp_tests::someone_elses("dana@example.test", 91);
    let armored = dana.public().to_armored_string().unwrap();
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let mut seams = crate::ui::kit_tests::pgp_tests::seams_with(secrets);
    seams.lookup = {
        let asked = asked.clone();
        // What a domain's Web Key Directory answering would leave in the store.
        Arc::new(move |client, address| {
            asked.lock().unwrap().push(address.to_owned());
            let found = client
                .keys()
                .import(
                    &mail_core::client::Vault::in_memory(),
                    armored.as_bytes(),
                    jiff::Timestamp::now(),
                )
                .map_err(|e| e.to_string())?;
            Ok(found.into_iter().next().map(|one| one.key))
        })
    };
    let draft = asking(&store, Some(Mode::Encrypt));
    let (mut window, seen) = window_with(store.clone(), draft, seams);
    let after = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let mut looked = click(&mut window.dom, last(&after, "aria-label", "Look up keys"));
    let markup = until(&mut window, &mut looked, |page| page.contains("Found dana")).await;
    assert_eq!(*asked.lock().unwrap(), ["dana@example.test"]);
    assert!(
        !markup.contains("Look up keys"),
        "the bar is still up: {markup}"
    );
    assert!(queued(&store).is_empty(), "a lookup sent it");

    let mut sent = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let give_up = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    while queued(&store).is_empty() && tokio::time::Instant::now() < give_up {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            window.dom.wait_for_work(),
        )
        .await;
        window.dom.render_immediate(&mut sent);
    }
    let out = queued(&store);
    assert_eq!(out.len(), 1);
    assert!(String::from_utf8_lossy(&out[0]).contains("multipart/encrypted"));
}

#[tokio::test]
async fn no_key_of_ones_own_offers_to_make_one() {
    let (store, _dir) = seeded();
    let draft = asking(&store, Some(Mode::Sign));
    let (mut window, seen) = window(store.clone(), draft, mail_core::client::Vault::in_memory());
    let after = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let markup = window.render();
    assert!(
        markup.contains("No OpenPGP key for me@example.test"),
        "{markup}"
    );
    assert!(queued(&store).is_empty());
    click(&mut window.dom, after.one("aria-label", "Create a key…"));
    // Making a key or importing a certificate is the sending account's page's.
    assert_eq!(
        ASKED.with(|asked| asked.borrow().asks()),
        [Some(mail_ui_kit::settings_at::SettingsAt::Account(
            acct_account()
        ))]
    );
}

#[tokio::test]
async fn a_locked_key_is_asked_for_in_the_bar_and_a_wrong_passphrase_said() {
    let (store, _dir) = seeded();
    let secrets = mail_core::client::Vault::in_memory();
    let passphrase = "kestrel over the hill";
    let key = email_crypto::openpgp::generate(
        "Me <me@example.test>",
        std::time::SystemTime::now(),
        &mut rand::rngs::StdRng::seed_from_u64(81),
    )
    .unwrap()
    .with_passphrase(passphrase, &mut rand::rngs::StdRng::seed_from_u64(82))
    .unwrap();
    mail_core::client::testing::core::pgp::keys::import(
        &store,
        &secrets,
        key.to_armored_string().unwrap().as_bytes(),
        jiff::Timestamp::now(),
    )
    .unwrap();
    let draft = asking(&store, Some(Mode::Sign));
    let (mut window, seen) = window(store.clone(), draft, secrets);

    let mut after = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let prompt = format!(
        "Passphrase for key {}",
        mail_ui_kit::pgp::short(key.fingerprint())
    );
    let markup = until(&mut window, &mut after, |page| page.contains(&prompt)).await;
    assert!(markup.contains(&prompt), "{markup}");
    assert!(queued(&store).is_empty());
    let page = window.page();
    assert!(matches!(
        window.dom.in_runtime(|| page.peek().seal_bar.clone()),
        SealBar::Locked { .. }
    ));

    let field = after.one("aria-label", &format!("Passphrase: {prompt}"));
    type_into(&mut window.dom, field, "not it");
    let mut wrong = click(&mut window.dom, after.one("aria-label", "Unlock and send"));
    let markup = until(&mut window, &mut wrong, |page| {
        page.contains("Wrong passphrase")
    })
    .await;
    assert!(markup.contains("Wrong passphrase."), "{markup}");
    assert!(queued(&store).is_empty());

    let all = after.merge(wrong);
    type_into(
        &mut window.dom,
        last(&all, "aria-label", &format!("Passphrase: {prompt}")),
        passphrase,
    );
    assert!(
        !window.render().contains(passphrase),
        "the passphrase is in the markup"
    );
    let shell = window.shell;
    assert!(
        !window
            .dom
            .in_runtime(|| format!("{:?} {:?}", shell.peek(), page.peek()))
            .contains(passphrase),
        "the passphrase is in the shell or the page"
    );
    let mut sent = click(&mut window.dom, last(&all, "aria-label", "Unlock and send"));
    let give_up = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    while queued(&store).is_empty() && tokio::time::Instant::now() < give_up {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            window.dom.wait_for_work(),
        )
        .await;
        window.dom.render_immediate(&mut sent);
    }
    let out = queued(&store);
    assert_eq!(out.len(), 1, "unlocked, it did not send");
    let text = String::from_utf8_lossy(&out[0]);
    assert!(text.contains("multipart/signed"), "{text}");
}

/// The bar asking for a missing key, then for a locked one, for the style lint in `style::tests`.
pub(in crate::ui) async fn drawn_states() -> String {
    let (store, _dir) = seeded();
    let draft = asking(&store, Some(Mode::Encrypt));
    let secrets = mail_core::client::Vault::in_memory();
    mail_core::client::testing::core::pgp::keys::generate(
        &store,
        &secrets,
        "me@example.test",
        jiff::Timestamp::now(),
    )
    .unwrap();
    let (mut window, seen) = window(store, draft, secrets);
    click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let mut markup = window.render();
    assert!(markup.contains("ds-inline-banner"), "{markup}");
    let mut page = window.page();
    window.dom.in_runtime(|| {
        page.write().seal_bar = SealBar::Locked {
            key: Fingerprint::V4([1; 20]),
            tried: mail_ui_kit::pgp::Tried::Wrong,
        };
    });
    markup += &window.render();
    assert!(markup.contains("unlock-field"), "{markup}");
    markup
}
