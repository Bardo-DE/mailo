//! What an earlier build left in the keyring and in the client files, as the text it wrote.
//!
//! Every value here is spelled out, and none is built by a type of the program: a type that reads
//! or writes one of them otherwise loses a person's saved sign-in, and fails here first. Values
//! are never changed to suit a type; a new format is a new row beside the old ones.

use keyring_core::api::CredentialStoreApi;
use mail_core::secrets::{Entry, Slot, Vault, clients};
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

/// Every name a slot's secret may be under: its own, and the one an earlier build filed it by.
#[tokio::test]
async fn each_slot_is_read_under_its_name_and_its_earlier_one() {
    let (_, json) = CREDENTIALS[0];
    for (slot, name, earlier) in [
        (
            Slot::IncomingPassword,
            "incoming",
            r#"{"kind":"incoming_password"}"#,
        ),
        (
            Slot::IncomingPassword,
            "incoming",
            r#"{"kind":"oauth_refresh"}"#,
        ),
        (
            Slot::OutgoingPassword,
            "outgoing",
            r#"{"kind":"outgoing_password"}"#,
        ),
        (
            Slot::ContactsPassword,
            "contacts",
            r#"{"kind":"service_password","v":"contacts"}"#,
        ),
        (Slot::ApiKey, "api-key", r#"{"kind":"api_key"}"#),
    ] {
        let store = keyring_core::mock::Store::new().unwrap();
        let old = format!("{ACCOUNT}:{earlier}");
        put(&store, "bardo", &old, json);
        let vault = Vault::over(store.clone(), "mailo");
        vault
            .get(&Entry::new(&account(), slot))
            .await
            .unwrap_or_else(|e| panic!("{earlier}: {e}"));
        assert_eq!(
            text(&store, "mailo", &format!("{ACCOUNT}/{name}")).as_deref(),
            Some(json),
            "{earlier}"
        );
        assert_eq!(text(&store, "bardo", &old), None, "{earlier}");
    }
}

/// The client file an account's sign-in may have been made with. An id that is in no other place
/// is what the account is renewed by; a row for an issuer mail is not read through, or for another
/// build channel, is no reason to refuse the file.
#[test]
fn the_client_file_is_read_with_its_secrets_endpoints_and_rows_for_others() {
    const CLIENTS: &str = r#"
[[client]]
issuer = "google"
channel = "stable"
client_id = "g.apps.googleusercontent.com"
client_secret = "GOCSPX-x"

[[client]]
issuer = "microsoft"
channel = "beta"
client_id = "another-channels"

[[client]]
issuer = "microsoft"
channel = "stable"
client_id = "ms"
[client.endpoints]
authorize = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize"
token = "https://login.microsoftonline.com/common/oauth2/v2.0/token"

[[client]]
issuer = "openrouter"
channel = "stable"
client_id = "or"
"#;
    let dir = tempfile::tempdir().unwrap();
    let own = dir.path().join("clients.toml");
    std::fs::write(&own, CLIENTS).unwrap();
    let registry = clients::load(&clients::Files {
        desktop: Some(own),
        ..clients::Files::default()
    })
    .unwrap();
    let google = clients::client(&registry, OAuthIssuer::Google).unwrap();
    assert_eq!(google.client_id, "g.apps.googleusercontent.com");
    assert_eq!(google.client_secret.as_ref().unwrap().expose(), "GOCSPX-x");
    let microsoft = clients::client(&registry, OAuthIssuer::Microsoft).unwrap();
    assert_eq!(microsoft.client_id, "ms");
    assert_eq!(
        clients::endpoints(microsoft).token.as_str(),
        "https://login.microsoftonline.com/common/oauth2/v2.0/token"
    );
    assert!(clients::personal_microsoft_ready(&registry));
}
