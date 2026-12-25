//! The names bardo's accounts layer filed secrets under, as the entries it wrote.
//!
//! The vault reads these once and moves them (`Vault::get`). Every entry here is spelled out, name
//! and value, as that layer left it in a macOS or Windows keyring; `vault/legacy.rs` pins what it
//! left on Linux. `stored_formats.rs` holds the name of each slot; these are the cases with more
//! than one entry to them. None is ever changed to suit the vault: if one fails, a person's saved
//! sign-in is what would be lost.

use keyring_core::api::CredentialStoreApi;
use mail_auth::{Credential, Entry, Slot, Vault};
use mail_domain::AccountId;
use std::sync::Arc;

const ACCOUNT: &str = "00000000-0000-4000-8000-00000000c0de";

const SIGN_IN: &str = r#"{"kind":"oauth","v":{"access":"ya29.a","refresh":"1//refresh","expires_at":1800000000,"granted":["mail","offline_access"]}}"#;
const PASSWORD: &str = r#"{"kind":"password","v":"x"}"#;

type Store = Arc<keyring_core::mock::Store>;

fn incoming() -> Entry {
    let account = AccountId::parse(ACCOUNT).unwrap();
    Entry::new(&account, Slot::IncomingPassword)
}

fn name(purpose: &str) -> String {
    format!(r#"{ACCOUNT}:{{"kind":"{purpose}"}}"#)
}

fn put(store: &Store, user: &str, text: &str) {
    let entry = store.build("bardo", user, None).unwrap();
    entry.set_password(text).unwrap();
}

fn held(store: &Store, user: &str) -> bool {
    let entry = store.build("bardo", user, None).unwrap();
    entry.get_password().is_ok()
}

fn refresh_of(credential: &Credential) -> &str {
    match credential {
        Credential::OAuth { refresh, .. } => refresh.expose(),
        other => panic!("not a sign-in: {other:?}"),
    }
}

/// An OAuth credential outgrew the Credential Manager's entry (1280 UTF-16 units), so it was cut:
/// the entry holds `bardo-parts:` and how many, and the parts are beside it, numbered from one.
#[tokio::test]
async fn a_credential_kept_in_parts_is_moved_whole_and_every_part_is_removed() {
    let store = keyring_core::mock::Store::new().unwrap();
    let refresh = "r".repeat(3000);
    let whole = SIGN_IN.replace("1//refresh", &refresh);
    let head = name("incoming_password");
    let parts: Vec<&[u8]> = whole.as_bytes().chunks(1280).collect();
    put(&store, &head, &format!("bardo-parts:{}", parts.len()));
    for (index, part) in parts.iter().enumerate() {
        let part = std::str::from_utf8(part).unwrap();
        put(&store, &format!("{head}#{}", index + 1), part);
    }

    let vault = Vault::over(store.clone(), "mailo");
    let got = vault.get(&incoming()).await.unwrap();
    assert_eq!(refresh_of(&got), refresh);
    assert!(!held(&store, &head));
    for index in 1..=parts.len() {
        assert!(!held(&store, &format!("{head}#{index}")), "part {index}");
    }
}

/// The refresh entry kept beside the incoming one: the same credential, the second thing read for
/// an account that has only it, and removed with the first.
#[tokio::test]
async fn the_oauth_refresh_entry_is_the_incoming_credential_of_an_account_that_has_only_it() {
    for purposes in [
        &["oauth_refresh"][..],
        &["incoming_password", "oauth_refresh"],
    ] {
        let store = keyring_core::mock::Store::new().unwrap();
        for purpose in purposes {
            put(&store, &name(purpose), SIGN_IN);
        }
        let vault = Vault::over(store.clone(), "mailo");
        let got = vault.get(&incoming()).await.unwrap();
        assert_eq!(refresh_of(&got), "1//refresh");
        for purpose in purposes {
            assert!(!held(&store, &name(purpose)), "{purpose}");
        }
    }
}

/// Removing an account removes what was kept for it, by the index kept with it, whatever the
/// purpose: also the ones mailo never wrote.
#[tokio::test]
async fn removing_an_account_removes_everything_its_index_lists() {
    let store = keyring_core::mock::Store::new().unwrap();
    let purposes = ["password", "outgoing_password", "device_key"];
    for purpose in purposes {
        put(&store, &name(purpose), PASSWORD);
    }
    let index = format!("{ACCOUNT}:index");
    put(
        &store,
        &index,
        r#"["{\"kind\":\"password\"}","{\"kind\":\"outgoing_password\"}","{\"kind\":\"device_key\"}"]"#,
    );
    let vault = Vault::over(store.clone(), "mailo");
    let account = AccountId::parse(ACCOUNT).unwrap();
    vault.delete_account(&account).await.unwrap();
    for purpose in purposes {
        assert!(!held(&store, &name(purpose)), "{purpose}");
    }
    assert!(!held(&store, &index));
}

/// The layer was porter before it was bardo, and wrote the same entries under that name: both
/// secrets of an account whose mail is read and sent by password, its index, and a sign-in in
/// parts, as a macOS and a Windows keyring held them.
#[tokio::test]
async fn what_was_kept_under_porters_name_is_moved_too() {
    let store = keyring_core::mock::Store::new().unwrap();
    let entry = |user: &str| store.build("porter", user, None).unwrap();
    let refresh = "r".repeat(3000);
    let whole = SIGN_IN.replace("1//refresh", &refresh);
    let head = name("incoming_password");
    let parts: Vec<&[u8]> = whole.as_bytes().chunks(1280).collect();
    entry(&head)
        .set_password(&format!("porter-parts:{}", parts.len()))
        .unwrap();
    for (index, part) in parts.iter().enumerate() {
        entry(&format!("{head}#{}", index + 1))
            .set_password(std::str::from_utf8(part).unwrap())
            .unwrap();
    }
    entry(&name("outgoing_password"))
        .set_password(PASSWORD)
        .unwrap();
    let index = format!("{ACCOUNT}:index");
    entry(&index).set_password("[]").unwrap();

    let vault = Vault::over(store.clone(), "mailo");
    assert_eq!(refresh_of(&vault.get(&incoming()).await.unwrap()), refresh);
    let account = AccountId::parse(ACCOUNT).unwrap();
    let outgoing = Entry::new(&account, Slot::OutgoingPassword);
    let sent_with = vault.get(&outgoing).await.unwrap();
    assert!(matches!(&sent_with, Credential::Password(text) if text.expose() == "x"));
    for user in [head.clone(), format!("{head}#1"), name("outgoing_password")] {
        assert!(entry(&user).get_password().is_err(), "{user} is left");
    }
    vault.delete_account(&account).await.unwrap();
    assert!(entry(&index).get_password().is_err());
}

/// A person who used both has the newer secret under the later name.
#[tokio::test]
async fn where_both_names_hold_a_sign_in_bardos_is_the_one_kept() {
    let store = keyring_core::mock::Store::new().unwrap();
    let older = SIGN_IN.replace("1//refresh", "older");
    let user = name("incoming_password");
    let porter = store.build("porter", &user, None).unwrap();
    porter.set_password(&older).unwrap();
    put(&store, &user, SIGN_IN);
    let vault = Vault::over(store.clone(), "mailo");
    assert_eq!(
        refresh_of(&vault.get(&incoming()).await.unwrap()),
        "1//refresh"
    );
    assert!(porter.get_password().is_err(), "the older one goes with it");
}
