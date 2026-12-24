//! Where an account's secrets were kept before the vault: the names bardo's accounts layer filed
//! them under, which the vault reads once and moves ([`super::Vault`]'s `move_in`).
//!
//! Every format here was written by released builds and is pinned by
//! `tests/secrets/legacy_formats.rs`, which writes with the layer that wrote them:
//!
//! - **macOS and Windows**: one keyring entry per secret, service `bardo`, user
//!   `{account}:{purpose}`, where `purpose` is the purpose's JSON (`{"kind":"incoming_password"}`).
//!   A value too long for the Credential Manager is in parts under the marker `bardo-parts:`
//!   ([`super::parts`]). An entry `{account}:index` lists the account's purposes as a JSON array
//!   of those strings.
//! - **Linux and the BSDs**: a Secret Service item written through oo7, with the attributes
//!   `service` = `bardo`, `account` and `purpose` (the same JSON), and the credential's JSON as
//!   its secret. It has no `username` attribute, which keyring-core's own entries are found by,
//!   so it is found by a search on its attributes.
//!
//! The secret is the credential's JSON in both: the vault keeps the same JSON, so a move copies
//! text and decodes nothing.

use super::{Slot, parts};
use keyring_core::{CredentialStore, Entry, Error, Result};
use mail_domain::AccountId;

/// The service every item was filed under.
pub(super) const SERVICE: &str = "bardo";

/// What the head of a value in parts begins with.
pub(super) const MARKER: &str = "bardo-parts:";

/// The purposes, as their JSON, that held what `slot` holds now, in the order they are tried.
///
/// An OAuth credential was kept twice, under `incoming_password` and under `oauth_refresh`, and
/// both were written together; the first is the one the sync path read. The second is the one
/// left to read for an account that has only it, and is removed with the first.
pub(super) fn purposes(slot: Slot) -> &'static [&'static str] {
    match slot {
        Slot::IncomingPassword => &[
            r#"{"kind":"incoming_password"}"#,
            r#"{"kind":"oauth_refresh"}"#,
        ],
        Slot::OutgoingPassword => &[r#"{"kind":"outgoing_password"}"#],
        Slot::ContactsPassword => &[r#"{"kind":"service_password","v":"contacts"}"#],
        Slot::ApiKey => &[r#"{"kind":"api_key"}"#],
    }
}

fn user(account: &AccountId, purpose: &str) -> String {
    format!("{account}:{purpose}")
}

fn index(account: &AccountId) -> String {
    format!("{account}:index")
}

/// Whether this platform's keyring is the Secret Service, whose old items are found by attributes.
const BY_ATTRIBUTES: bool = cfg!(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))
));

/// The items of `account` found by their attributes: those of `purpose`, or all of them.
///
/// A store that does not honour a search on attributes (keyring-core's mock matches only service
/// and user) would answer with items that are not these, so each answer is checked against what
/// was asked.
fn items(
    store: &CredentialStore,
    account: &AccountId,
    purpose: Option<&str>,
) -> Result<Vec<Entry>> {
    if !BY_ATTRIBUTES {
        return Ok(Vec::new());
    }
    let mut spec =
        std::collections::HashMap::from([("service", SERVICE), ("account", account.as_str())]);
    if let Some(purpose) = purpose {
        spec.insert("purpose", purpose);
    }
    let mut found = Vec::new();
    let searched = match store.search(&spec) {
        Ok(searched) => searched,
        // A store that cannot search has no items of this kind.
        Err(Error::NotSupportedByStore(_)) => return Ok(found),
        Err(e) => return Err(e),
    };
    for entry in searched {
        match entry.get_attributes() {
            Ok(held)
                if spec
                    .iter()
                    .all(|(k, v)| held.get(*k).map(String::as_str) == Some(*v)) =>
            {
                found.push(entry);
            }
            Ok(_) | Err(Error::NoEntry) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(found)
}

fn read_purpose(
    store: &CredentialStore,
    account: &AccountId,
    purpose: &str,
) -> Result<Option<String>> {
    if let Some(value) = parts::read(store, SERVICE, &user(account, purpose), MARKER)? {
        return Ok(Some(value));
    }
    for entry in items(store, account, Some(purpose))? {
        match entry.get_password() {
            Ok(value) => return Ok(Some(value)),
            Err(Error::NoEntry) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

fn remove_purpose(store: &CredentialStore, account: &AccountId, purpose: &str) -> Result<()> {
    parts::remove(store, SERVICE, &user(account, purpose), MARKER)?;
    for entry in items(store, account, Some(purpose))? {
        match entry.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The credential's JSON the old layer kept for `slot` of `account`, or `None` when it kept none.
pub(super) fn read(
    store: &CredentialStore,
    account: &AccountId,
    slot: Slot,
) -> Result<Option<String>> {
    for purpose in purposes(slot) {
        if let Some(value) = read_purpose(store, account, purpose)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

/// Removes everything the old layer kept for `slot` of `account`.
pub(super) fn remove(store: &CredentialStore, account: &AccountId, slot: Slot) -> Result<()> {
    for purpose in purposes(slot) {
        remove_purpose(store, account, purpose)?;
    }
    Ok(())
}

/// Removes everything the old layer kept for `account`, whatever the purpose: what its index
/// lists, and every item with its attributes.
pub(super) fn remove_account(store: &CredentialStore, account: &AccountId) -> Result<()> {
    // An unreadable index lists nothing; the purposes mailo moves are removed by name below.
    let listed = parts::read(store, SERVICE, &index(account), MARKER)?
        // an unreadable index lists nothing
        .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
        .unwrap_or_default(); // see above
    for purpose in listed {
        parts::remove(store, SERVICE, &user(account, &purpose), MARKER)?;
    }
    parts::remove(store, SERVICE, &index(account), MARKER)?;
    for entry in items(store, account, None)? {
        match entry.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyring_core::api::CredentialStoreApi as _;
    use mail_domain::id::account_id_from_uuid;

    fn account() -> AccountId {
        account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000c0de"))
    }

    /// The keys, spelled out: the names every released build wrote, which no refactor may move.
    #[test]
    fn the_old_names_are_spelled_as_released_builds_spelled_them() {
        assert_eq!(SERVICE, "bardo");
        assert_eq!(MARKER, "bardo-parts:");
        assert_eq!(
            user(&account(), purposes(Slot::IncomingPassword)[0]),
            r#"00000000-0000-4000-8000-00000000c0de:{"kind":"incoming_password"}"#
        );
        assert_eq!(
            user(&account(), purposes(Slot::IncomingPassword)[1]),
            r#"00000000-0000-4000-8000-00000000c0de:{"kind":"oauth_refresh"}"#
        );
        assert_eq!(
            user(&account(), purposes(Slot::OutgoingPassword)[0]),
            r#"00000000-0000-4000-8000-00000000c0de:{"kind":"outgoing_password"}"#
        );
        assert_eq!(
            user(&account(), purposes(Slot::ContactsPassword)[0]),
            r#"00000000-0000-4000-8000-00000000c0de:{"kind":"service_password","v":"contacts"}"#
        );
        assert_eq!(
            user(&account(), purposes(Slot::ApiKey)[0]),
            r#"00000000-0000-4000-8000-00000000c0de:{"kind":"api_key"}"#
        );
        assert_eq!(
            index(&account()),
            "00000000-0000-4000-8000-00000000c0de:index"
        );
    }

    #[test]
    fn an_entry_of_the_old_layer_is_read_whole_in_parts_and_removed_with_them() {
        let store = keyring_core::mock::Store::new().unwrap();
        let name = user(&account(), purposes(Slot::OutgoingPassword)[0]);
        parts::write(
            &*store,
            SERVICE,
            &name,
            MARKER,
            Some(8),
            r#"{"kind":"password","v":"hunter2"}"#,
        )
        .unwrap();
        // As it was written: a head under the old marker, and the parts beside it.
        let head = store
            .build(SERVICE, &name, None)
            .unwrap()
            .get_password()
            .unwrap();
        assert!(head.starts_with("bardo-parts:"), "{head}");
        assert_eq!(
            read(&*store, &account(), Slot::OutgoingPassword)
                .unwrap()
                .as_deref(),
            Some(r#"{"kind":"password","v":"hunter2"}"#)
        );
        remove(&*store, &account(), Slot::OutgoingPassword).unwrap();
        assert_eq!(
            read(&*store, &account(), Slot::OutgoingPassword).unwrap(),
            None
        );
    }

    #[test]
    fn an_oauth_credential_kept_twice_is_read_from_the_first_and_both_are_removed() {
        let store = keyring_core::mock::Store::new().unwrap();
        let put = |purpose: &str, text: &str| {
            store
                .build(SERVICE, &user(&account(), purpose), None)
                .unwrap()
                .set_password(text)
                .unwrap();
        };
        put(purposes(Slot::IncomingPassword)[1], "second");
        assert_eq!(
            read(&*store, &account(), Slot::IncomingPassword)
                .unwrap()
                .as_deref(),
            Some("second"),
            "an account with only the refresh entry still has its credential"
        );
        put(purposes(Slot::IncomingPassword)[0], "first");
        assert_eq!(
            read(&*store, &account(), Slot::IncomingPassword)
                .unwrap()
                .as_deref(),
            Some("first")
        );
        remove(&*store, &account(), Slot::IncomingPassword).unwrap();
        assert_eq!(
            read(&*store, &account(), Slot::IncomingPassword).unwrap(),
            None
        );
    }

    #[test]
    fn removing_an_account_removes_what_its_index_lists_and_the_index() {
        let store = keyring_core::mock::Store::new().unwrap();
        let odd = r#"{"kind":"device_key"}"#;
        for purpose in [purposes(Slot::ApiKey)[0], odd] {
            store
                .build(SERVICE, &user(&account(), purpose), None)
                .unwrap()
                .set_password("x")
                .unwrap();
        }
        let listed = serde_json::to_string(&[purposes(Slot::ApiKey)[0], odd]).unwrap();
        store
            .build(SERVICE, &index(&account()), None)
            .unwrap()
            .set_password(&listed)
            .unwrap();
        remove_account(&*store, &account()).unwrap();
        for name in [
            user(&account(), purposes(Slot::ApiKey)[0]),
            user(&account(), odd),
            index(&account()),
        ] {
            assert!(
                matches!(
                    store.build(SERVICE, &name, None).unwrap().get_password(),
                    Err(Error::NoEntry)
                ),
                "{name}"
            );
        }
    }

    /// A Secret Service item as oo7 wrote it: attributes `service`, `account` and `purpose`, the
    /// credential's JSON as the secret, and no `username`.
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    mod secret_service {
        use super::*;
        use keyring_core::api::{CredentialApi, CredentialStoreApi};
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};

        #[derive(Debug)]
        struct Item {
            attributes: HashMap<String, String>,
            secret: Mutex<Option<Vec<u8>>>,
        }

        impl CredentialApi for Item {
            fn set_secret(&self, secret: &[u8]) -> Result<()> {
                *self.secret.lock().unwrap() = Some(secret.to_vec());
                Ok(())
            }
            fn get_secret(&self) -> Result<Vec<u8>> {
                self.secret.lock().unwrap().clone().ok_or(Error::NoEntry)
            }
            fn get_attributes(&self) -> Result<HashMap<String, String>> {
                Ok(self.attributes.clone())
            }
            fn delete_credential(&self) -> Result<()> {
                self.secret
                    .lock()
                    .unwrap()
                    .take()
                    .map(|_| ())
                    .ok_or(Error::NoEntry)
            }
            fn get_credential(&self) -> Result<Option<Arc<keyring_core::Credential>>> {
                Ok(None)
            }
            fn get_specifiers(&self) -> Option<(String, String)> {
                None
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        /// What a lookup by service and user finds in a store of such items: nothing.
        #[derive(Debug)]
        struct Absent;

        impl CredentialApi for Absent {
            fn set_secret(&self, _: &[u8]) -> Result<()> {
                Err(Error::NotSupportedByStore("a test store".into()))
            }
            fn get_secret(&self) -> Result<Vec<u8>> {
                Err(Error::NoEntry)
            }
            fn delete_credential(&self) -> Result<()> {
                Err(Error::NoEntry)
            }
            fn get_credential(&self) -> Result<Option<Arc<keyring_core::Credential>>> {
                Ok(None)
            }
            fn get_specifiers(&self) -> Option<(String, String)> {
                None
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        #[derive(Debug, Default)]
        struct Service(Mutex<Vec<Arc<Item>>>);

        impl Service {
            fn file(&self, account: &AccountId, purpose: &str, text: &str) {
                self.0.lock().unwrap().push(Arc::new(Item {
                    attributes: HashMap::from([
                        ("service".to_owned(), SERVICE.to_owned()),
                        ("account".to_owned(), account.to_string()),
                        ("purpose".to_owned(), purpose.to_owned()),
                    ]),
                    secret: Mutex::new(Some(text.as_bytes().to_vec())),
                }));
            }
        }

        impl CredentialStoreApi for Service {
            fn vendor(&self) -> String {
                "a Secret Service of items without usernames".into()
            }
            fn id(&self) -> String {
                "test".into()
            }
            fn build(&self, _: &str, _: &str, _: Option<&HashMap<&str, &str>>) -> Result<Entry> {
                Ok(Entry::new_with_credential(Arc::new(Absent)))
            }
            fn search(&self, spec: &HashMap<&str, &str>) -> Result<Vec<Entry>> {
                Ok(self
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|item| {
                        spec.iter()
                            .all(|(k, v)| item.attributes.get(*k).map(String::as_str) == Some(*v))
                    })
                    .map(|item| Entry::new_with_credential(item.clone()))
                    .collect())
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        #[test]
        fn an_item_written_through_oo7_is_found_by_its_attributes_and_removed() {
            let service = Arc::new(Service::default());
            let other = account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000beef"));
            service.file(&account(), purposes(Slot::OutgoingPassword)[0], "mine");
            service.file(&other, purposes(Slot::OutgoingPassword)[0], "theirs");
            let store: Arc<CredentialStore> = service;
            assert_eq!(
                read(&*store, &account(), Slot::OutgoingPassword)
                    .unwrap()
                    .as_deref(),
                Some("mine")
            );
            assert_eq!(read(&*store, &account(), Slot::ApiKey).unwrap(), None);
            remove_account(&*store, &account()).unwrap();
            assert_eq!(
                read(&*store, &account(), Slot::OutgoingPassword).unwrap(),
                None
            );
            assert_eq!(
                read(&*store, &other, Slot::OutgoingPassword)
                    .unwrap()
                    .as_deref(),
                Some("theirs"),
                "another account's item is not touched"
            );
        }

        /// keyring-core's mock matches a search on service and user only, whatever else is asked;
        /// what it answers is checked, so another account's entry is never taken for this one's.
        #[test]
        fn a_store_that_ignores_attributes_does_not_hand_over_other_items() {
            let store = keyring_core::mock::Store::new().unwrap();
            store
                .build(SERVICE, "somebody-else", None)
                .unwrap()
                .set_password("x")
                .unwrap();
            assert_eq!(
                read(&*store, &account(), Slot::OutgoingPassword).unwrap(),
                None
            );
        }
    }
}
