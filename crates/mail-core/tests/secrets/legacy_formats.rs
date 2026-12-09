//! The names bardo's accounts layer filed secrets under, proven against the layer that wrote them.
//!
//! The vault reads these once and moves them (`Vault::get`). The tests here write with
//! `account-secrets`' own store, exactly as released builds did, over keyring-core's mock (on
//! macOS and Windows that is how they were written; on Linux they were Secret Service items,
//! which `vault/legacy.rs` pins with a store of its own), and read with the vault. If bardo's layer
//! files a purpose differently, or cuts a value differently, these fail before a person's saved
//! sign-in does.
//!
//! These go with the dev-dependencies they use (`account-secrets`, `account-keyring-chunked`),
//! when the move from bardo's names is dropped.

use account_capability::CapabilityKind;
use account_core::{Credential, GrantedScopes, SecretKey, SecretPurpose, SecretText};
use account_secrets::{Secrets, SecretsError, StoreSecrets, attributes};
use base_time::UnixSeconds;
use keyring_core::api::CredentialStoreApi;
use mail_core::secrets::{Entry, Slot, Vault, VaultError};
use mail_domain::AccountId;
use std::sync::Arc;

const ACCOUNT: &str = "00000000-0000-4000-8000-00000000c0de";

fn account() -> AccountId {
    AccountId::parse(ACCOUNT).unwrap()
}

fn key(purpose: SecretPurpose) -> SecretKey {
    SecretKey {
        account: account_core::AccountId::parse(ACCOUNT).unwrap(),
        purpose,
    }
}

fn password(text: &str) -> Credential {
    Credential::Password(SecretText::new(text))
}

fn oauth(refresh: &str) -> Credential {
    Credential::OAuth {
        access: SecretText::new("ya29.".to_owned() + &"a".repeat(1500)),
        refresh: SecretText::new(refresh),
        expires_at: UnixSeconds(1_800_000_000),
        granted: GrantedScopes::of(["mail", "offline_access"]),
    }
}

fn held(store: &Arc<keyring_core::mock::Store>, service: &str, user: &str) -> bool {
    store
        .build(service, user, None)
        .unwrap()
        .get_password()
        .is_ok()
}

/// What each of mailo's slots was filed under, spelled out: the old key strings, which no change
/// to either layer may move.
#[tokio::test]
async fn each_slot_is_found_under_the_name_bardo_filed_its_purpose_by() {
    for (purpose, slot, json) in [
        (
            SecretPurpose::IncomingPassword,
            Slot::IncomingPassword,
            r#"{"kind":"incoming_password"}"#,
        ),
        (
            SecretPurpose::OutgoingPassword,
            Slot::OutgoingPassword,
            r#"{"kind":"outgoing_password"}"#,
        ),
        (
            SecretPurpose::ServicePassword(CapabilityKind::Contacts),
            Slot::ContactsPassword,
            r#"{"kind":"service_password","v":"contacts"}"#,
        ),
        (SecretPurpose::ApiKey, Slot::ApiKey, r#"{"kind":"api_key"}"#),
    ] {
        let store = keyring_core::mock::Store::new().unwrap();
        let old = StoreSecrets::new(store.clone());
        let filed = attributes(&key(purpose));
        assert_eq!(filed.service, "bardo");
        assert_eq!(filed.purpose, json, "{purpose:?}");
        old.put(&key(purpose), &password("hunter2")).await.unwrap();
        let name = format!("{ACCOUNT}:{json}");
        assert!(held(&store, "bardo", &name), "{name}");

        let vault = Vault::over(store.clone(), "mailo");
        let entry = Entry::new(&account(), slot);
        assert_eq!(
            vault.get(&entry).await.unwrap(),
            password("hunter2"),
            "{slot:?}"
        );
        assert!(
            !held(&store, "bardo", &name),
            "moved, so the old one is gone: {name}"
        );
        assert!(held(
            &store,
            "mailo",
            &format!("{ACCOUNT}/{}", slot_name(slot))
        ));
        assert_eq!(
            old.get(&key(purpose)).await.unwrap_err(),
            SecretsError::Missing,
            "{purpose:?}"
        );
    }
}

fn slot_name(slot: Slot) -> &'static str {
    match slot {
        Slot::IncomingPassword => "incoming",
        Slot::OutgoingPassword => "outgoing",
        Slot::ContactsPassword => "contacts",
        Slot::ApiKey => "api-key",
    }
}

/// An OAuth credential outgrew the Credential Manager's entry; bardo's layer cut it into parts
/// under `bardo-parts:`, and the vault reads them whole and removes every one.
#[tokio::test]
async fn a_credential_bardo_cut_into_parts_is_moved_whole_and_every_part_is_removed() {
    let store = keyring_core::mock::Store::new().unwrap();
    let old = StoreSecrets::chunked(store.clone(), 1280);
    let long = oauth(&"r".repeat(900));
    old.put(&key(SecretPurpose::IncomingPassword), &long)
        .await
        .unwrap();
    let name = format!(r#"{ACCOUNT}:{{"kind":"incoming_password"}}"#);
    let head = store
        .build("bardo", &name, None)
        .unwrap()
        .get_password()
        .unwrap();
    assert!(head.starts_with("bardo-parts:"), "{head}");
    assert!(held(&store, "bardo", &format!("{name}#1")));

    let vault = Vault::over(store.clone(), "mailo");
    let got = vault
        .get(&Entry::new(&account(), Slot::IncomingPassword))
        .await
        .unwrap();
    assert_eq!(got, long);
    for index in 1..=3 {
        assert!(
            !held(&store, "bardo", &format!("{name}#{index}")),
            "part {index}"
        );
    }
    assert!(!held(&store, "bardo", &name));
}

/// The refresh entry bardo's layer kept beside the incoming one: the same credential, the
/// second thing read for an account that has only it, and removed with the first.
#[tokio::test]
async fn the_oauth_refresh_entry_is_the_incoming_credential_of_an_account_that_has_only_it() {
    let store = keyring_core::mock::Store::new().unwrap();
    let old = StoreSecrets::new(store.clone());
    old.put(&key(SecretPurpose::OAuthRefresh), &oauth("1//refresh"))
        .await
        .unwrap();
    let vault = Vault::over(store.clone(), "mailo");
    assert_eq!(
        vault
            .get(&Entry::new(&account(), Slot::IncomingPassword))
            .await
            .unwrap(),
        oauth("1//refresh")
    );
    assert!(!held(
        &store,
        "bardo",
        &format!(r#"{ACCOUNT}:{{"kind":"oauth_refresh"}}"#)
    ));

    // Both, as `account add` wrote them: one move, both gone.
    let store = keyring_core::mock::Store::new().unwrap();
    let old = StoreSecrets::new(store.clone());
    for purpose in [SecretPurpose::IncomingPassword, SecretPurpose::OAuthRefresh] {
        old.put(&key(purpose), &oauth("1//refresh")).await.unwrap();
    }
    let vault = Vault::over(store.clone(), "mailo");
    vault
        .get(&Entry::new(&account(), Slot::IncomingPassword))
        .await
        .unwrap();
    for purpose in [SecretPurpose::IncomingPassword, SecretPurpose::OAuthRefresh] {
        assert_eq!(
            old.get(&key(purpose)).await.unwrap_err(),
            SecretsError::Missing
        );
    }
}

/// Removing an account removes what bardo's layer kept for it, by its own index, whatever the
/// purpose: also the ones mailo never wrote.
#[tokio::test]
async fn removing_an_account_removes_everything_bardos_layer_listed_for_it() {
    let store = keyring_core::mock::Store::new().unwrap();
    let old = StoreSecrets::new(store.clone());
    for purpose in [
        SecretPurpose::Password,
        SecretPurpose::OutgoingPassword,
        SecretPurpose::DeviceKey,
    ] {
        old.put(&key(purpose), &password("x")).await.unwrap();
    }
    assert!(held(&store, "bardo", &format!("{ACCOUNT}:index")));
    let vault = Vault::over(store.clone(), "mailo");
    vault.delete_account(&account()).await.unwrap();
    for purpose in [
        SecretPurpose::Password,
        SecretPurpose::OutgoingPassword,
        SecretPurpose::DeviceKey,
    ] {
        assert_eq!(
            old.get(&key(purpose)).await.unwrap_err(),
            SecretsError::Missing,
            "{purpose:?}"
        );
    }
    assert!(!held(&store, "bardo", &format!("{ACCOUNT}:index")));
}

#[tokio::test]
async fn nothing_under_either_name_is_not_found() {
    let vault = Vault::over(keyring_core::mock::Store::new().unwrap(), "mailo");
    assert!(matches!(
        vault
            .get(&Entry::new(&account(), Slot::IncomingPassword))
            .await,
        Err(VaultError::NotFound)
    ));
}
