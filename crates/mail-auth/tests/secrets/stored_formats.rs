//! What an earlier build left in the keyring and in the client files, as the text it wrote.
//!
//! Every value here is spelled out, and none is built by a type of the program: a type that reads
//! or writes one of them otherwise loses a person's saved sign-in, and fails here first. Values
//! are never changed to suit a type; a new format is a new row beside the old ones.

use keyring_core::api::CredentialStoreApi;
use mail_auth::{Entry, Slot, Vault, clients};
use mail_domain::AccountId;
use mail_domain::OAuthIssuer;
use std::sync::Arc;

const ACCOUNT: &str = "00000000-0000-4000-8000-00000000c0de";

/// Each kind of secret, as it is written.
const CREDENTIALS: &[(&str, &str)] = &[
    ("a password", r#"{"kind":"password","v":"hunter2 é \"q\""}"#),
    (
        "an OAuth sign-in",
        r#"{"kind":"oauth","v":{"access":"ya29.a","refresh":"1//r","expires_at":1800000000,"granted":["https://mail.google.com/","offline_access"]}}"#,
    ),
    (
        "an OAuth sign-in kept before the granted scopes were",
        r#"{"kind":"oauth","v":{"access":"ya29.a","refresh":"1//r","expires_at":1800000000}}"#,
    ),
    ("a JMAP token", r#"{"kind":"bearer","v":"fmu1-token"}"#),
    ("an API key", r#"{"kind":"api_key","v":"key"}"#),
];

fn account() -> AccountId {
    AccountId::parse(ACCOUNT).unwrap()
}

type Store = Arc<keyring_core::mock::Store>;

fn put(store: &Store, service: &str, user: &str, text: &str) {
    let entry = store.build(service, user, None).unwrap();
    entry.set_password(text).unwrap();
}

fn text(store: &Store, service: &str, user: &str) -> Option<String> {
    store
        .build(service, user, None)
        .unwrap()
        .get_password()
        .ok() // none is kept under that name
}

/// Read under its own name, and written back exactly as it was.
#[tokio::test]
async fn each_kind_of_secret_is_read_and_written_as_the_same_text() {
    for (what, json) in CREDENTIALS {
        let store = keyring_core::mock::Store::new().unwrap();
        put(&store, "mailo", &format!("{ACCOUNT}/incoming"), json);
        let vault = Vault::over(store.clone(), "mailo");
        let got = vault
            .get(&Entry::new(&account(), Slot::IncomingPassword))
            .await
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        let to = Entry::new(&account(), Slot::OutgoingPassword);
        vault.set(&to, &got).await.unwrap();
        assert_eq!(
            text(&store, "mailo", &format!("{ACCOUNT}/outgoing")).as_deref(),
            Some(*json),
            "{what}"
        );
    }
}

/// The name each slot's secret is under.
#[tokio::test]
async fn each_slot_is_read_under_its_name() {
    let (_, json) = CREDENTIALS[0];
    for (slot, name) in [
        (Slot::IncomingPassword, "incoming"),
        (Slot::OutgoingPassword, "outgoing"),
        (Slot::ContactsPassword, "contacts"),
        (Slot::ApiKey, "api-key"),
    ] {
        let store = keyring_core::mock::Store::new().unwrap();
        put(&store, "mailo", &format!("{ACCOUNT}/{name}"), json);
        let vault = Vault::over(store.clone(), "mailo");
        vault
            .get(&Entry::new(&account(), slot))
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

/// The client file an account's sign-in may have been made with. An id that is in no other place
/// is what the account is renewed by; a row for an issuer mail is not read through is no reason
/// to refuse the file, and what this build does not read is written back.
#[test]
fn the_client_file_is_read_with_its_secrets_endpoints_and_unread_keys_and_they_are_kept() {
    const CLIENTS: &str = r#"{
  "imported": true,
  "registrations": [
    {"issuer": "google", "client_id": "g.apps.googleusercontent.com", "client_secret": "GOCSPX-x"},
    {
      "issuer": "microsoft",
      "client_id": "ms",
      "endpoints": {
        "auth": "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
        "token": "https://login.microsoftonline.com/common/oauth2/v2.0/token"
      }
    },
    {"issuer": "openrouter", "client_id": "or"}
  ],
  "replaced": [{"issuer": "google", "client_id": "earlier"}]
}"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("oauth.json");
    std::fs::write(&path, CLIENTS).unwrap();
    let registry = clients::load(Some(&path)).unwrap();
    let google = clients::client(&registry, &OAuthIssuer::Google).unwrap();
    assert_eq!(google.client_id, "g.apps.googleusercontent.com");
    assert_eq!(google.client_secret.as_ref().unwrap().expose(), "GOCSPX-x");
    let microsoft = clients::client(&registry, &OAuthIssuer::Microsoft).unwrap();
    assert_eq!(microsoft.client_id, "ms");
    assert_eq!(
        microsoft.endpoints.token.as_str(),
        "https://login.microsoftonline.com/common/oauth2/v2.0/token"
    );
    assert!(clients::personal_microsoft_ready(&registry));

    clients::remember(Some(&path), google).unwrap();
    let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    let (before, after) = (
        read(CLIENTS),
        read(&std::fs::read_to_string(&path).unwrap()),
    );
    assert_eq!(after, before);
}
