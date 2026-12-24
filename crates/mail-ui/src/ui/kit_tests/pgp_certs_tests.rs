//! The certificates Settings lists, as drawn on an account's page then on Other Keys: the user's
//! own certificates first, an identity file's password asked for in a sheet and never drawn,
//! deleting a private key asked again in an alert, trust given and taken back — and the OpenPGP
//! half's dates.

use std::sync::Arc;

use dioxus::prelude::*;
use dioxus_core::VirtualDom;
use email_crypto::openpgp::Fingerprint;
use mail_core::client::testing::Store;
use mail_domain::signing::{SigningKeyId, SigningKeyRef};
use mail_domain::*;

use super::pgp_keys_tests::{alert_button, pick, settle};
use super::pgp_smime_tests::{PASSWORD, identity_file, trust_root, with_identity};
use super::pgp_tests::{own_key, seams_with};
use crate::ui::fixtures::smime_support::pki;
use crate::ui::fixtures::{
    Seen, acct_account, click, dispatching, drain_seen, rebuild_settled, seeded, type_into,
};
use mail_ui_kit::pgp::certs::ordered;
use mail_ui_kit::pgp::key_row::lifetime;
use mail_ui_kit::pgp::keys::{KeysPage, Whose};
use mail_ui_kit::pgp::{Seams, cert_short, short};

/// The page inside a the UI kit root, as the Settings window has it.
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

async fn sheet(store: &Arc<Store>, seams: Seams) -> (VirtualDom, Seen) {
    dispatching();
    let mut dom = VirtualDom::new_with_props(Page, ())
        .with_root_context(crate::ui::fixtures::client(store))
        .with_root_context(seams);
    let seen = rebuild_settled(&mut dom).await;
    let seen = seen.merge(drain_seen(&mut dom));
    (dom, seen)
}

fn markup(dom: &VirtualDom) -> String {
    dioxus_ssr::render(dom).replace("&#39;", "'")
}

fn cert(fingerprint: u8, secret: SecretHeld) -> SmimeCert {
    let at = jiff::Timestamp::now();
    SmimeCert {
        fingerprint: email_crypto::smime::Fingerprint::from([fingerprint; 32]),
        subject: format!("CN=Cert {fingerprint}"),
        issuer: "CN=CA".to_owned(),
        serial: "01".to_owned(),
        emails: vec![],
        not_before: at,
        not_after: at,
        der: vec![],
        chain: vec![],
        source: CertSource::Imported,
        first_seen: at,
        last_seen: at,
        trust: KeyTrust::Unverified,
        secret,
    }
}

fn holds(secrets: &mail_core::client::Vault, cert: &SmimeCert) -> bool {
    secrets
        .signing_key(&SigningKeyRef {
            account: acct_account(),
            key: SigningKeyId::Smime(cert.fingerprint),
        })
        .is_ok()
}

#[test]
fn the_users_own_certificates_come_first() {
    let listed = ordered(vec![
        cert(1, SecretHeld::Absent),
        cert(2, SecretHeld::Held),
        cert(3, SecretHeld::Absent),
        cert(4, SecretHeld::Held),
    ]);
    let order: Vec<u8> = listed.iter().map(|c| c.fingerprint.as_bytes()[0]).collect();
    assert_eq!(order, [2, 4, 1, 3]);
}

#[tokio::test]
async fn certificates_are_listed_own_first_with_what_is_known_of_each() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    trust_root(&store, &secrets).await;
    let mine = with_identity(&store, &secrets).await;
    let (dom, _) = sheet(&store, seams_with(secrets)).await;
    let page = markup(&dom);
    // Mine, then the authorities its file carried, then the root imported first of all.
    let at_mine = page.find(&cert_short(mine.fingerprint)).unwrap();
    let at_root = page
        .find(&cert_short(pki().root.cert.fingerprint()))
        .unwrap();
    assert!(at_mine < at_root, "{page}");
    assert!(page.contains("CN=Me"), "{page}");
    assert!(
        page.contains(
            "me@example.test · valid 2026-01-01 to 2028-01-01 · issued by CN=Example Test Mail CA"
        ),
        "{page}"
    );
    assert!(
        page.contains("your identity · not trusted by you · private key held here"),
        "{page}"
    );
    assert!(page.contains("imported · trusted by you"), "{page}");
}

#[tokio::test]
async fn an_identity_files_password_is_asked_in_a_sheet_and_never_drawn() {
    let (store, dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let file = dir.path().join("me.p12");
    std::fs::write(&file, identity_file()).unwrap();
    let mut seams = seams_with(secrets.clone());
    seams.pick = Arc::new(move || Some(file.clone()));
    let (mut dom, seen) = sheet(&store, seams).await;

    let mut asked = click(
        &mut dom,
        seen.all("aria-label", "Import a certificate or identity…")[0],
    );
    settle(&mut dom, &mut asked).await;
    let prompt = "me.p12 is an identity file. Type its password to import it.";
    assert!(markup(&dom).contains(prompt), "{}", markup(&dom));
    assert!(
        crate::ui::fixtures::client(&store)
            .stored()
            .smime_certs()
            .await
            .unwrap()
            .is_empty(),
        "imported unasked"
    );

    let typed = type_into(
        &mut dom,
        asked.one("aria-label", &format!("Password: {prompt}")),
        PASSWORD,
    );
    assert!(
        !markup(&dom).contains(PASSWORD),
        "the password is in the markup"
    );
    let mut done = click(&mut dom, asked.merge(typed).one("aria-label", "Import"));
    settle(&mut dom, &mut done).await;
    let page = markup(&dom);
    assert!(
        !crate::ui::fixtures::client(&store)
            .stored()
            .smime_certs()
            .await
            .unwrap()
            .is_empty(),
        "the identity was not imported"
    );
    assert!(!page.contains(PASSWORD), "the password is in the markup");
    assert!(!page.contains(prompt), "still asking: {page}");
    let own = mail_core::client::testing::core::smime::own_cert(
        &store,
        "me@example.test",
        jiff::Timestamp::now(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(holds(&secrets, &own));
}

#[tokio::test]
async fn deleting_a_certificate_with_its_private_key_is_asked_again_first() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let mine = with_identity(&store, &secrets).await;
    let (mut dom, seen) = sheet(&store, seams_with(secrets.clone())).await;
    let id = cert_short(mine.fingerprint);

    let asked = pick(&mut dom, &seen, &id, mail_ui_model::copy::menus::DELETE).await;
    assert!(markup(&dom).contains("private key is deleted too"));
    assert!(
        crate::ui::fixtures::client(&store)
            .stored()
            .smime_cert(mine.fingerprint)
            .await
            .unwrap()
            .is_some()
    );
    assert!(holds(&secrets, &mine));
    // Cancel, the alert's default, keeps it.
    click(&mut dom, alert_button(&asked, Some("return")));
    let _ = drain_seen(&mut dom);
    assert!(!markup(&dom).contains("private key is deleted too"));

    let asked = pick(&mut dom, &seen, &id, mail_ui_model::copy::menus::DELETE).await;
    let mut done = click(&mut dom, alert_button(&asked, None));
    settle(&mut dom, &mut done).await;
    assert!(
        crate::ui::fixtures::client(&store)
            .stored()
            .smime_cert(mine.fingerprint)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !holds(&secrets, &mine),
        "the private key is still in the keyring"
    );
}

#[tokio::test]
async fn a_certificate_is_trusted_and_the_trust_taken_back() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let root = pki().root.cert.fingerprint();
    mail_core::client::testing::core::smime::certs::import(
        &store,
        &secrets,
        pki().root.cert.to_pem().unwrap().as_bytes(),
        &|| None,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let (mut dom, seen) = sheet(&store, seams_with(secrets)).await;
    let id = cert_short(root);
    let trust = async |store: &Arc<Store>| {
        crate::ui::fixtures::client(store)
            .stored()
            .smime_cert(root)
            .await
            .unwrap()
            .unwrap()
            .trust
    };

    let mut trusted = pick(&mut dom, &seen, &id, mail_ui_model::copy::menus::TRUST).await;
    settle(&mut dom, &mut trusted).await;
    assert_eq!(trust(&store).await, KeyTrust::Verified);
    assert!(markup(&dom).contains("trusted by you"));
    let mut untrusted = pick(&mut dom, &seen, &id, mail_ui_model::copy::menus::DONT_TRUST).await;
    settle(&mut dom, &mut untrusted).await;
    assert_eq!(trust(&store).await, KeyTrust::Unverified);
}

#[test]
fn a_keys_dates_are_said_as_far_as_they_are_known() {
    let now = jiff::Timestamp::now();
    let key = |created: Option<i64>, expires: Option<i64>| PgpKey {
        fingerprint: Fingerprint::V4([1; 20]),
        key_ids: vec![],
        user_ids: vec![],
        emails: vec![],
        key: vec![],
        source: KeySource::Imported,
        first_seen: now,
        last_seen: now,
        trust: KeyTrust::Unverified,
        created: created.map(|days| now + jiff::SignedDuration::from_hours(24 * days)),
        expires: expires.map(|days| now + jiff::SignedDuration::from_hours(24 * days)),
        secret: SecretHeld::Absent,
    };
    let day = |days: i64| {
        (now + jiff::SignedDuration::from_hours(24 * days))
            .strftime("%Y-%m-%d")
            .to_string()
    };
    let cases = [
        (
            key(Some(-30), None),
            vec![
                format!("created {}", day(-30)),
                "does not expire".to_owned(),
            ],
        ),
        (
            key(Some(-30), Some(700)),
            vec![
                format!("created {}", day(-30)),
                format!("expires {}", day(700)),
            ],
        ),
        (
            key(Some(-900), Some(-10)),
            vec![
                format!("created {}", day(-900)),
                format!("expired {}", day(-10)),
            ],
        ),
        // Dates never read from the key: nothing is claimed.
        (key(None, None), vec![]),
    ];
    for (given, want) in cases {
        assert_eq!(
            lifetime(&given, now),
            want,
            "{:?} {:?}",
            given.created,
            given.expires
        );
    }
}

#[tokio::test]
async fn the_sheet_says_when_a_key_was_made_and_until_when_it_holds() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let key = own_key(&store, &secrets).await;
    let stored = crate::ui::fixtures::client(&store)
        .stored()
        .pgp_key(key.fingerprint)
        .await
        .unwrap()
        .unwrap();
    assert!(stored.created.is_some(), "a key made here knows when");
    let (dom, _) = sheet(&store, seams_with(secrets)).await;
    let page = markup(&dom);
    assert!(page.contains(&short(key.fingerprint)), "{page}");
    for said in lifetime(&stored, jiff::Timestamp::now()) {
        assert!(page.contains(&said), "{said} missing: {page}");
    }
}

/// The certificates' page asks for an identity file's password, says a change on the row it
/// changed, and asks before it deletes.
#[tokio::test]
async fn the_certificates_ask_and_say_what_changed() {
    let (store, dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let mine = with_identity(&store, &secrets).await;
    trust_root(&store, &secrets).await;
    let file = dir.path().join("me.p12");
    std::fs::write(&file, identity_file()).unwrap();
    let mut seams = seams_with(secrets);
    seams.pick = Arc::new(move || Some(file.clone()));
    let (mut dom, seen) = sheet(&store, seams).await;
    let mut asked = click(
        &mut dom,
        seen.all("aria-label", "Import a certificate or identity…")[0],
    );
    settle(&mut dom, &mut asked).await;
    let mut page = markup(&dom);
    assert!(page.contains("keys-ask"), "{page}");
    let root = cert_short(pki().root.cert.fingerprint());
    let mut untrusted = pick(
        &mut dom,
        &seen,
        &root,
        mail_ui_model::copy::menus::DONT_TRUST,
    )
    .await;
    settle(&mut dom, &mut untrusted).await;
    // What a change came to is read on the row it changed.
    let changed = markup(&dom);
    assert!(
        page.contains("· trusted by you") && !changed.contains("· trusted by you"),
        "{changed}"
    );
    page += &changed;
    pick(
        &mut dom,
        &seen,
        &cert_short(mine.fingerprint),
        mail_ui_model::copy::menus::DELETE,
    )
    .await;
    // The question is the UI kit's alert, drawn in the root's overlay the render after it asks.
    crate::ui::fixtures::drain(&mut dom);
    page += &markup(&dom);
    assert!(page.contains("class=\"ds-alert\""), "{page}");
}
