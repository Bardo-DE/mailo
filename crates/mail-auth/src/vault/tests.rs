use super::hooked::hooked;
use super::*;
use crate::SecretText;
use keyring_core::api::CredentialStoreApi;
use keyring_core::mock::Store as Mock;
use mail_domain::id::account_id_from_uuid;
use mail_domain::signing::SigningKeyId;
use std::sync::atomic::{AtomicU32, Ordering};

fn account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000c0de"))
}

fn other() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000beef"))
}

fn password(text: &str) -> Credential {
    Credential::Password(SecretText::new(text))
}

fn oauth(refresh: &str) -> Credential {
    Credential::OAuth {
        access: SecretText::new("ya29.access"),
        refresh: SecretText::new(refresh),
        expires_at: jiff::Timestamp::from_second(1_800_000_000).unwrap(),
        granted: None,
    }
}

/// What the keyring holds under `service` and `user`, as the keyring holds it.
fn raw(store: &Arc<Mock>, service: &str, user: &str) -> Option<String> {
    match store.build(service, user, None).unwrap().get_password() {
        Ok(value) => Some(value),
        Err(keyring_core::Error::NoEntry) => None,
        Err(other) => panic!("{other}"),
    }
}

fn put_raw(store: &Arc<Mock>, service: &str, user: &str, text: &str) {
    store
        .build(service, user, None)
        .unwrap()
        .set_password(text)
        .unwrap();
}

const PASSWORD: &str = r#"{"kind":"password","v":"hunter2"}"#;

fn refused_call() -> keyring_core::Error {
    keyring_core::Error::PlatformFailure(Box::new(std::io::Error::other("refused")))
}

fn memory() -> (Vault, Arc<Mock>) {
    let store = Mock::new().unwrap();
    (Vault::over(store.clone(), SERVICE), store)
}

// The names.

#[test]
fn an_entry_is_one_keyring_entry_under_mailo_named_by_account_and_slot() {
    let (vault, store) = memory();
    for (slot, name) in [
        (Slot::IncomingPassword, "incoming"),
        (Slot::OutgoingPassword, "outgoing"),
        (Slot::ContactsPassword, "contacts"),
        (Slot::ApiKey, "api-key"),
    ] {
        vault
            .blocking_set(&Entry::new(&account(), slot), &password("hunter2"))
            .unwrap();
        assert_eq!(
            raw(
                &store,
                "mailo",
                &format!("00000000-0000-4000-8000-00000000c0de/{name}")
            )
            .as_deref(),
            Some(PASSWORD),
            "{name}"
        );
    }
    assert_eq!(Slot::ALL.len(), 4);
}

#[tokio::test]
async fn a_secret_is_set_read_and_deleted_alone() {
    let (vault, _) = memory();
    let (mine, contacts) = (
        Entry::new(&account(), Slot::IncomingPassword),
        Entry::new(&account(), Slot::ContactsPassword),
    );
    let theirs = Entry::new(&other(), Slot::IncomingPassword);
    vault.set(&mine, &password("a")).await.unwrap();
    vault.set(&contacts, &password("b")).await.unwrap();
    vault.set(&theirs, &password("c")).await.unwrap();
    vault.delete(&contacts).await.unwrap();
    assert!(matches!(vault.get(&contacts).await, Err(Error::NotFound)));
    assert_eq!(vault.get(&mine).await.unwrap(), password("a"));
    // Deleting what is not there is what was asked for.
    vault.delete(&contacts).await.unwrap();
    vault.set(&contacts, &password("b")).await.unwrap();
    vault.delete_account(&account()).await.unwrap();
    assert!(matches!(vault.get(&mine).await, Err(Error::NotFound)));
    assert!(matches!(vault.get(&contacts).await, Err(Error::NotFound)));
    assert_eq!(vault.get(&theirs).await.unwrap(), password("c"));
}

#[test]
fn what_does_not_decode_is_unreadable_not_missing() {
    let (vault, store) = memory();
    put_raw(
        &store,
        "mailo",
        "00000000-0000-4000-8000-00000000c0de/incoming",
        "not json",
    );
    assert!(matches!(
        vault.blocking_get(&Entry::new(&account(), Slot::IncomingPassword)),
        Err(Error::Unreadable(_))
    ));
}

#[test]
fn a_vault_without_a_keyring_refuses_to_read_or_write_and_removes_nothing_successfully() {
    let vault = Vault::unavailable();
    let entry = Entry::new(&account(), Slot::IncomingPassword);
    assert!(matches!(
        vault.blocking_get(&entry),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        vault.blocking_set(&entry, &password("x")),
        Err(Error::Unavailable(_))
    ));
    vault.blocking_delete(&entry).unwrap();
    vault.blocking_delete_account(&account()).unwrap();
}

#[test]
fn a_keyring_error_is_told_apart_by_what_a_person_can_do_about_it() {
    use keyring_core::Error as Core;
    let gone = || Box::new(std::io::Error::other("gone"));
    assert!(matches!(refused(Core::NoEntry), Error::NotFound));
    assert!(matches!(
        refused(Core::NoStorageAccess(gone())),
        Error::Locked
    ));
    assert!(matches!(
        refused(Core::PlatformFailure(gone())),
        Error::Unavailable(_)
    ));
    assert!(matches!(
        refused(Core::BadEncoding(vec![0xff])),
        Error::Unreadable(_)
    ));
    assert!(matches!(
        refused(Core::BadDataFormat(vec![], gone())),
        Error::Unreadable(_)
    ));
}

#[test]
fn in_a_test_the_default_vault_is_a_directory_and_never_the_keyring() {
    let vault = Vault::default();
    let entry = Entry::new(&account(), Slot::ApiKey);
    vault.blocking_set(&entry, &password("scratch")).unwrap();
    assert_eq!(vault.blocking_get(&entry).unwrap(), password("scratch"));
    vault.blocking_delete(&entry).unwrap();
    assert!(matches!(vault.blocking_get(&entry), Err(Error::NotFound)));
}

// A value over the Credential Manager's limit.

#[test]
fn a_credential_over_the_limit_is_kept_in_parts_read_whole_and_deleted_without_leaving_one() {
    let store = Mock::new().unwrap();
    // Room for the head's marker and a part, as the Windows limit is for ours.
    let vault = Vault::chunked(store.clone(), 40);
    let entry = Entry::new(&account(), Slot::IncomingPassword);
    let long = oauth(&"r".repeat(200));
    vault.blocking_set(&entry, &long).unwrap();
    let user = "00000000-0000-4000-8000-00000000c0de/incoming";
    let head = raw(&store, "mailo", user).unwrap();
    assert!(head.starts_with("mailo-parts:"), "{head}");
    assert!(raw(&store, "mailo", &format!("{user}#1")).is_some());
    assert_eq!(vault.blocking_get(&entry).unwrap(), long);
    vault.blocking_set(&entry, &password("short")).unwrap();
    assert!(
        raw(&store, "mailo", &format!("{user}#1")).is_none(),
        "the old parts go"
    );
    vault.blocking_set(&entry, &long).unwrap();
    vault.blocking_delete(&entry).unwrap();
    assert!(raw(&store, "mailo", user).is_none());
    assert!(raw(&store, "mailo", &format!("{user}#1")).is_none());
}

// A keyring that does not answer.

#[test]
fn a_keyring_that_does_not_answer_is_not_a_missing_secret() {
    let (vault, _) = hooked(|call, _, _| (call == "get").then(refused_call));
    let entry = Entry::new(&account(), Slot::OutgoingPassword);
    assert!(matches!(
        vault.blocking_get(&entry),
        Err(Error::Unavailable(_))
    ));
}

// Blocking.

#[test]
fn the_vault_runs_inside_a_runtime_whose_keyring_starts_one() {
    // What zbus's blocking API does under its `tokio` feature: a runtime of its own for each
    // call, which panics on a thread that is driving one.
    let (vault, _) = hooked(|_, _, _| {
        tokio::runtime::Runtime::new().unwrap().block_on(async {});
        None
    });
    let entry = Entry::new(&account(), Slot::IncomingPassword);
    let key = SigningKeyRef::privacy_relay();
    let outer = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .build()
        .unwrap();
    outer.block_on(async {
        vault.set(&entry, &password("a")).await.unwrap();
        assert_eq!(vault.get(&entry).await.unwrap(), password("a"));
        vault.blocking_set(&entry, &password("b")).unwrap();
        assert_eq!(vault.blocking_get(&entry).unwrap(), password("b"));
        let secret = SigningSecret::OpenPgp("-----BEGIN PGP PRIVATE KEY BLOCK-----".into());
        vault.blocking_set_signing_key(&key, &secret).unwrap();
        assert_eq!(vault.blocking_signing_key(&key).unwrap(), secret);
        vault.blocking_delete_signing_key(&key).unwrap();
        assert!(vault.blocking_signing_key(&key).is_err());
    });
}

// The kept store.

fn gone() -> keyring_core::Error {
    keyring_core::Error::PlatformFailure(Box::new(std::io::Error::other("the daemon left the bus")))
}

#[test]
fn a_kept_store_that_stops_answering_is_opened_again_within_the_same_call() {
    let kept: Kept<u32> = Kept::new();
    let opens = AtomicU32::new(0);
    let open = || Ok(Arc::new(opens.fetch_add(1, Ordering::SeqCst) + 1));
    // The daemon restarts after the first store is opened: only stores from 2 on answer.
    let read = |store: Arc<u32>| match *store >= 2 {
        true => Ok(*store),
        false => Err(gone()),
    };
    assert_eq!(kept.run(open, |store| Ok(*store)).ok(), Some(1));
    assert_eq!(
        kept.run(open, read).ok(),
        Some(2),
        "the call reached the new daemon"
    );
    assert_eq!(
        kept.run(open, read).ok(),
        Some(2),
        "and the new store is kept"
    );
    assert_eq!(opens.load(Ordering::SeqCst), 2);
}

#[test]
fn a_store_that_answers_about_an_entry_is_kept() {
    let kept: Kept<()> = Kept::new();
    let opens = AtomicU32::new(0);
    let open = || {
        opens.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(()))
    };
    assert!(
        kept.run(open, |_| Err::<(), _>(keyring_core::Error::NoEntry))
            .is_err()
    );
    assert_eq!(opens.load(Ordering::SeqCst), 1, "opened once, never again");
    assert!(kept.run(open, |_| Err::<(), _>(gone())).is_err());
    assert_eq!(
        opens.load(Ordering::SeqCst),
        2,
        "an unreachable store is opened again"
    );
}

// Signing keys.

const OPENPGP: &str = include_str!("../../tests/fixtures/keyring/openpgp.json");
const SMIME: &str = include_str!("../../tests/fixtures/keyring/smime.json");

fn pgp_ref() -> SigningKeyRef {
    SigningKeyRef {
        account: account(),
        key: SigningKeyId::OpenPgp(email_crypto::openpgp::Fingerprint::V4([7; 20])),
    }
}

/// The frozen fixtures are what the signing keys read and write, byte for byte.
#[test]
fn the_frozen_signing_fixtures_read_and_write_back_through_the_vault() {
    let (vault, store) = memory();
    for (text, id) in [
        (
            OPENPGP,
            SigningKeyId::OpenPgp(email_crypto::openpgp::Fingerprint::V4([1; 20])),
        ),
        (
            SMIME,
            SigningKeyId::Smime(email_crypto::smime::Fingerprint::from([2; 32])),
        ),
    ] {
        let key = SigningKeyRef {
            account: account(),
            key: id,
        };
        let entries: Vec<Stored> = serde_json::from_str(text).unwrap();
        // Written the way every earlier build wrote it: the entry is the one JSON value.
        let user = signing::user(&key);
        put_raw(
            &store,
            "mailo",
            &user,
            &serde_json::to_string(&entries[0]).unwrap(),
        );
        let secret = vault.blocking_signing_key(&key).unwrap();
        vault.blocking_set_signing_key(&key, &secret).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw(&store, "mailo", &user).unwrap())
                .unwrap(),
            serde_json::to_value(&entries[0]).unwrap()
        );
    }
}

#[test]
fn a_key_over_the_credential_managers_limit_is_kept_in_parts_and_forgotten_whole() {
    let store = Mock::new().unwrap();
    let vault = Vault::chunked(store.clone(), 1280);
    let armored = format!(
        "-----BEGIN PGP PRIVATE KEY BLOCK-----\n{}\n-----END PGP PRIVATE KEY BLOCK-----",
        "x".repeat(6000)
    );
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
        "y".repeat(4000)
    );
    let smime = SigningKeyRef {
        account: account(),
        key: SigningKeyId::Smime(email_crypto::smime::Fingerprint::from([9; 32])),
    };
    for (key, secret) in [
        (pgp_ref(), SigningSecret::OpenPgp(armored)),
        (smime, SigningSecret::SmimeKey(pem)),
    ] {
        vault.blocking_set_signing_key(&key, &secret).unwrap();
        let user = signing::user(&key);
        let head = raw(&store, "mailo", &user).unwrap();
        assert!(head.starts_with("mailo-parts:"), "{head}");
        assert!(raw(&store, "mailo", &format!("{user}#1")).is_some());
        assert_eq!(vault.blocking_signing_key(&key).unwrap(), secret);
        vault.blocking_delete_signing_key(&key).unwrap();
        assert!(raw(&store, "mailo", &user).is_none());
        assert!(raw(&store, "mailo", &format!("{user}#1")).is_none());
        assert!(vault.blocking_signing_key(&key).is_err());
    }
}

/// Two Profiles may hold the same key. Each keeps its own entry, under its own service, and
/// deleting one leaves the other.
#[test]
fn two_services_keep_the_same_key_apart() {
    let store = Mock::new().unwrap();
    let default = Vault::over(store.clone(), "mailo");
    let work = Vault::over(store.clone(), "mailo/0123abcd");
    let (first, second) = (
        SigningSecret::OpenPgp("first".into()),
        SigningSecret::OpenPgp("second".into()),
    );
    default
        .blocking_set_signing_key(&pgp_ref(), &first)
        .unwrap();
    assert!(
        work.blocking_signing_key(&pgp_ref()).is_err(),
        "the other service has none"
    );
    work.blocking_set_signing_key(&pgp_ref(), &second).unwrap();
    assert_eq!(default.blocking_signing_key(&pgp_ref()).unwrap(), first);
    assert_eq!(work.blocking_signing_key(&pgp_ref()).unwrap(), second);
    // The default's entry is where every earlier build kept it.
    assert!(raw(&store, "mailo", &signing::user(&pgp_ref())).is_some());
    work.blocking_delete_signing_key(&pgp_ref()).unwrap();
    assert!(work.blocking_signing_key(&pgp_ref()).is_err());
    assert_eq!(default.blocking_signing_key(&pgp_ref()).unwrap(), first);
}

#[test]
fn an_account_entry_is_not_a_signing_key() {
    let (vault, _) = memory();
    vault
        .blocking_set(
            &Entry::new(&account(), Slot::IncomingPassword),
            &password("x"),
        )
        .unwrap();
    assert!(vault.blocking_signing_key(&pgp_ref()).is_err());
}
