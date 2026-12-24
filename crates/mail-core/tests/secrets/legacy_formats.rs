//! The names bardo's accounts layer filed secrets under, as the entries it wrote.
//!
//! The vault reads these once and moves them (`Vault::get`). Every entry here is spelled out, name
//! and value, as that layer left it in a macOS or Windows keyring; `vault/legacy.rs` pins what it
//! left on Linux. `stored_formats.rs` holds the name of each slot; these are the cases with more
//! than one entry to them. None is ever changed to suit the vault: if one fails, a person's saved
//! sign-in is what would be lost.

use keyring_core::api::CredentialStoreApi;
use mail_core::secrets::{Credential, Entry, Slot, Vault, VaultError};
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

#[tokio::test]
async fn nothing_under_either_name_is_not_found() {
    let vault = Vault::over(keyring_core::mock::Store::new().unwrap(), "mailo");
    assert!(matches!(
        vault.get(&incoming()).await,
        Err(VaultError::NotFound)
    ));
}
