//! The composer's one protection control, and S/MIME from it: the control can never ask for
//! both protections, what `smime::check` says stands in the way is said in the warning bar, and
//! a locked OpenPGP key is known by the send's typed error.

use email_crypto::openpgp::Fingerprint;
use rand::SeedableRng;

use super::*;
use crate::compose::composer::protection::{Protection, items, label, pick};
use crate::compose::composer::seal::SealBar;
use crate::ui::fixtures::smime_support::{Person, identity, pki, rng};
use crate::ui::fixtures::{Seen, acct_account, click, rebuild_into, seeded, settle_quiet_seen};
use std::sync::Arc;

thread_local! {
    /// The Settings windows the page last drawn asked for: the composer's bar sends a key to
    /// make to the sending account's page in Settings.
    static ASKED: std::cell::RefCell<Arc<crate::ui::settings_tests::window::Asked>> =
        std::cell::RefCell::new(Arc::default());
}

const PASSWORD: &str = "p12 password";

/// Every choice the menu offers, by key.
fn keys() -> Vec<String> {
    items(Protection::None)
        .into_iter()
        .map(|item| item.key)
        .collect()
}

/// A draft to dana asking `openpgp` and `smime`, stored.
async fn asking(store: &Store, openpgp: Option<Mode>, smime: Option<Mode>) -> Draft {
    let to = [Address {
        name: Some("Dana Whitfield".to_owned()),
        email: "dana@example.test".parse().unwrap(),
    }];
    mail_core::client::testing::in_write!(store, |write| {
        let mut draft = mail_core::client::testing::core::compose::draft_new(
            &mut write,
            acct_account(),
            &to,
            "Plans",
            "see you there",
            jiff::Timestamp::now(),
            &mail_logic::compose::Writing::PLAIN,
        )
        .await
        .unwrap();
        draft.openpgp = openpgp;
        draft.smime = smime;
        mail_core::client::testing::core::compose::save(&mut write, &draft)
            .await
            .unwrap();
        draft
    })
}

async fn window(client: Client, draft: Draft, secrets: mail_core::client::Vault) -> (Window, Seen) {
    crate::ui::fixtures::dispatching();
    let mut dom = VirtualDom::new_with_props(PageHarness, PageHarnessProps { draft })
        .with_root_context(client)
        .with_root_context(crate::ui::kit_tests::pgp_tests::seams_with(secrets))
        .with_root_context(mail_ui_kit::settings_at::SettingsWindows(ASKED.with(
            |asked| {
                let fresh = Arc::new(crate::ui::settings_tests::window::Asked::default());
                *asked.borrow_mut() = fresh.clone();
                fresh
            },
        )));
    let first = rebuild_into(&mut dom);
    let seen = first.merge(settle_quiet_seen(&mut dom).await);
    let desk = DESK.with(Cell::get).unwrap();
    let shell = SHELL.with(Cell::get).unwrap();
    (Window { dom, desk, shell }, seen)
}

#[test]
fn the_one_control_can_never_ask_for_both_protections() {
    // A draft asking both, as only another client could leave one: the page reads one of them.
    let mut both = draft_of("");
    both.openpgp = Some(Mode::Sign);
    both.smime = Some(Mode::Encrypt);
    let read = Page::of(&both, Vec::new(), Vec::new());
    assert_eq!(read.protection, Protection::OpenPgp(Mode::Sign));
    let saved = read.apply_to(&both, at(1));
    assert_eq!((saved.openpgp, saved.smime), (Some(Mode::Sign), None));

    // From every choice, every pick, over a stored draft that asked both: never both.
    let keys = keys();
    for from in &keys {
        for to in &keys {
            let mut page = Page::of(&both, Vec::new(), Vec::new());
            pick(&mut page, from);
            pick(&mut page, to);
            let draft = page.apply_to(&both, at(2));
            assert!(
                draft.openpgp.is_none() || draft.smime.is_none(),
                "{from} then {to} asked for both: {:?} {:?}",
                draft.openpgp,
                draft.smime
            );
            // And the draft reads back as the choice made.
            assert_eq!(Protection::of(&draft), page.protection, "{from} then {to}");
        }
    }
    // Taking encryption off keeps the scheme's signature and never crosses schemes.
    for (given, want) in [
        (
            Protection::Smime(Mode::SignAndEncrypt),
            Protection::Smime(Mode::Sign),
        ),
        (Protection::Smime(Mode::Encrypt), Protection::None),
        (
            Protection::OpenPgp(Mode::SignAndEncrypt),
            Protection::OpenPgp(Mode::Sign),
        ),
        (
            Protection::OpenPgp(Mode::Sign),
            Protection::OpenPgp(Mode::Sign),
        ),
    ] {
        assert_eq!(given.without_encryption(), want);
    }
}

#[test]
fn picking_smime_clears_openpgp() {
    let mut base = draft_of("");
    base.openpgp = Some(Mode::SignAndEncrypt);
    let mut page = Page::of(&base, Vec::new(), Vec::new());
    assert_eq!(label(page.protection), "OpenPGP · Sign and Encrypt");
    page.seal_bar = SealBar::NoOwnKey("me@example.test".to_owned());
    pick(&mut page, "smime-sign");
    assert_eq!(page.protection, Protection::Smime(Mode::Sign));
    assert_eq!(
        page.seal_bar,
        SealBar::Clear,
        "a bar about the old choice stayed"
    );
    assert_eq!(label(page.protection), "S/MIME · Sign");
    let draft = page.apply_to(&base, at(1));
    assert_eq!((draft.openpgp, draft.smime), (None, Some(Mode::Sign)));
    // And back: OpenPGP clears S/MIME.
    pick(&mut page, "pgp-encrypt");
    let draft = page.apply_to(&draft, at(2));
    assert_eq!((draft.openpgp, draft.smime), (Some(Mode::Encrypt), None));
}

#[tokio::test]
async fn the_row_offers_both_schemes_in_one_menu_and_saves_the_choice() {
    let (store, _dir) = seeded().await;
    let client = crate::ui::fixtures::client(&store);
    let draft = asking(&store, Some(Mode::Sign), None).await;
    let (mut window, seen) = window(
        client.clone(),
        draft.clone(),
        mail_core::client::Vault::in_memory(),
    )
    .await;
    click(
        &mut window.dom,
        seen.one("aria-label", "Security: OpenPGP · Sign"),
    );
    let markup = window.render();
    assert!(
        markup.contains(">OpenPGP<") && markup.contains(">S/MIME<"),
        "{markup}"
    );
    assert!(
        !markup.contains("data-row=\"openpgp\""),
        "a second row: {markup}"
    );
    let mut page = window.page();
    window
        .dom
        .in_runtime(|| pick(&mut page.write(), "smime-sign-encrypt"));
    {
        let _runtime = window.enter();
        crate::compose::composer::life::save_shown(&client, page, jiff::Timestamp::now())
            .await
            .unwrap();
    }
    let stored = client.stored().draft(draft.id).await.unwrap();
    assert_eq!(
        (stored.openpgp, stored.smime),
        (None, Some(Mode::SignAndEncrypt))
    );
}

#[tokio::test]
async fn what_smime_check_says_stands_in_the_way_is_said_in_the_bar() {
    let (store, _dir) = seeded().await;
    let client = crate::ui::fixtures::client(&store);
    let secrets = mail_core::client::Vault::in_memory();
    let draft = asking(&store, None, Some(Mode::Encrypt)).await;
    let (mut window, seen) = window(client.clone(), draft.clone(), secrets.clone()).await;

    // No certificate of my own.
    let after = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    )
    .merge(crate::ui::fixtures::settle_quiet_seen(&mut window.dom).await);
    let markup = window.render();
    assert!(
        markup.contains("No S/MIME certificate for me@example.test"),
        "{markup}"
    );
    assert!(markup.contains("class=\"ds-inline-banner\""), "{markup}");
    assert!(markup.contains("Send without S/MIME"), "{markup}");
    click(
        &mut window.dom,
        after.one("aria-label", "Import your certificate…"),
    );
    // The ask is made once the draft's account is read, a task of the page's.
    crate::ui::fixtures::settle_until(
        &mut window.dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(50),
        std::time::Duration::from_secs(10),
        |_| !ASKED.with(|asked| asked.borrow().asks()).is_empty(),
    )
    .await;
    // Making a key or importing a certificate is the sending account's page's.
    assert_eq!(
        ASKED.with(|asked| asked.borrow().asks()),
        [Some(mail_ui_kit::settings_at::SettingsAt::Account(
            acct_account(),
            mail_ui_kit::view::PageId::ACCOUNT,
        ))]
    );

    // With one, dana has none: S/MIME has no directory to ask, so only sending without
    // encryption is offered, and how her certificate would come is said.
    let me = identity(pki(), &Person::new("Me", &["me@example.test"], 20, 2001));
    let file = me.to_pkcs12(PASSWORD, &mut rng(1)).unwrap();
    mail_core::client::testing::core::smime::certs::import(
        &store,
        &secrets,
        &file,
        &|| Some(PASSWORD.to_owned()),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let after = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    )
    .merge(crate::ui::fixtures::settle_quiet_seen(&mut window.dom).await);
    let markup = window.render();
    assert!(
        markup.contains("No S/MIME certificate for dana@example.test"),
        "{markup}"
    );
    assert!(!markup.contains("Look Up Keys"), "{markup}");
    let page = window.page();
    assert_eq!(
        window.dom.in_runtime(|| page.peek().seal_bar.clone()),
        SealBar::NoCertFor(vec!["dana@example.test".to_owned()])
    );

    click(
        &mut window.dom,
        after.one("aria-label", "Send Without Encryption"),
    );
    window.settled().await;
    // S/MIME Encrypt without encryption is nothing: the plain send is queued at once.
    let stored = client.stored().draft(draft.id).await.unwrap();
    assert_eq!((stored.openpgp, stored.smime), (None, None));
    assert_ne!(stored.state, SendState::Editing, "nothing was sent");
}

#[tokio::test]
async fn a_locked_openpgp_key_is_known_by_the_sends_typed_error() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let key = email_crypto::openpgp::generate(
        "Me <me@example.test>",
        std::time::SystemTime::now(),
        &mut rand::rngs::StdRng::seed_from_u64(83),
    )
    .unwrap()
    .with_passphrase("owl at dusk", &mut rand::rngs::StdRng::seed_from_u64(84))
    .unwrap();
    mail_core::client::testing::core::pgp::keys::import(
        &store,
        &secrets,
        key.to_armored_string().unwrap().as_bytes(),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let draft = asking(&store, Some(Mode::Sign), None).await;

    // The data side's answer, typed: the key, whether or not a passphrase was asked for.
    let refused = crate::compose::composer::life::queue(
        &crate::ui::fixtures::client(&store),
        &secrets.clone(),
        mail_logic::protection::no_passphrase,
        draft.id,
        mail_logic::compose::Leaves::Now,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.locked(), Some(key.fingerprint()));

    // Given one, and the wrong one, it is still that key: the window says "try again".
    let wrong = |_: Fingerprint| Some("not the words".to_owned());
    let refused = crate::compose::composer::life::queue(
        &crate::ui::fixtures::client(&store),
        &secrets.clone(),
        wrong,
        draft.id,
        mail_logic::compose::Leaves::Now,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.locked(), Some(key.fingerprint()));
    assert_eq!(queued(&store).await, 0, "something was queued");
}
