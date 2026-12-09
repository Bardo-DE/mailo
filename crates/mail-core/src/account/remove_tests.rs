//! Removing an account forgets its sign-in and every row that names it, and nothing else; when
//! it cannot, nothing at all.

use super::{RemoveError, remove};
use crate::account::{Credentials, add_with_password};
use crate::secrets::ClientRegistry;
use crate::support_tests::block_on;
use crate::support_tests::{now, pop3};
use account_core::Credential;
use mail_domain::AccountId;
use mail_domain::id::new_account_id;
use mail_logic::password::Password;
use mail_store::SqliteStore;

const KEPT: &str = "kept@example.edu";
const GONE: &str = "gone@example.edu";

/// A store with two password accounts, each with a label of its own, and the keyring holding
/// both passwords.
fn two_accounts(secrets: &crate::secrets::Vault) -> SqliteStore {
    let store = mail_store::testing::in_memory();
    for address in [KEPT, GONE] {
        let password = Password::new(format!("{address}-secret"));
        block_on(add_with_password(
            &store,
            address,
            Some(&pop3(None)),
            false,
            false,
            now(),
            Credentials {
                password: Some(&password),
                saved: &ClientRegistry::default(),
                secrets,
                environment: &crate::Environment::default(),
                on_url: &|url| panic!("a password account asked for a browser: {url}"),
                signed: None,
            },
        ))
        .unwrap();
        store
            .create_label(account_of(&store, address), "travel")
            .unwrap();
    }
    store
}

fn account_of(store: &SqliteStore, address: &str) -> AccountId {
    store
        .account_by_address(address)
        .unwrap()
        .expect("the account")
        .id
}

/// How many rows name `account`, in every table with an `account` column and in `accounts`.
fn rows_naming(store: &SqliteStore, account: AccountId) -> i64 {
    mail_store::testing::rows_naming(store, account)
}

fn password_of(secrets: &crate::secrets::Vault, account: AccountId) -> Option<Credential> {
    secrets
        .blocking_get(&crate::secrets::Entry::new(
            &account,
            crate::secrets::Slot::IncomingPassword,
        ))
        .ok()
}

#[test]
fn removing_an_account_forgets_its_sign_in_and_every_row_naming_it_and_nothing_else() {
    let secrets = crate::secrets::Vault::in_memory();
    let store = two_accounts(&secrets);
    let gone = account_of(&store, GONE);
    let kept = account_of(&store, KEPT);
    assert!(
        rows_naming(&store, gone.clone()) >= 3,
        "the fixture has nothing to remove"
    );
    let before = rows_naming(&store, kept.clone());

    let removed = block_on(remove(&store, &secrets, gone.clone())).unwrap();

    assert_eq!(removed.address, GONE);
    assert_eq!(rows_naming(&store, gone.clone()), 0);
    assert_eq!(password_of(&secrets, gone), None);
    assert_eq!(rows_naming(&store, kept.clone()), before);
    assert!(password_of(&secrets, kept).is_some());
}

#[test]
fn an_account_already_removed_is_unknown() {
    let secrets = crate::secrets::Vault::in_memory();
    let store = two_accounts(&secrets);
    let gone = account_of(&store, GONE);
    block_on(remove(&store, &secrets, gone.clone())).unwrap();
    for account in [gone, new_account_id()] {
        assert!(matches!(
            block_on(remove(&store, &secrets, account)),
            Err(RemoveError::Unknown)
        ));
    }
}

#[test]
fn the_account_that_keeps_mail_here_is_refused_and_kept() {
    let secrets = crate::secrets::Vault::in_memory();
    let store = two_accounts(&secrets);
    let local = crate::account::local(&store, now()).unwrap();
    assert!(matches!(
        block_on(remove(&store, &secrets, local.clone())),
        Err(RemoveError::Local)
    ));
    assert!(rows_naming(&store, local) > 0);
}

#[test]
fn a_keyring_that_will_not_forget_stops_the_removal_with_nothing_deleted() {
    // A keyring that is locked: it reads, and refuses to forget anything.
    let secrets = crate::secrets::Vault::locked_on_delete();
    let store = two_accounts(&secrets);
    let gone = account_of(&store, GONE);
    let before = rows_naming(&store, gone.clone());

    let refused = block_on(remove(&store, &secrets, gone.clone()));

    assert!(
        matches!(&refused, Err(RemoveError::Keyring(said)) if said.contains("locked")),
        "{refused:?}"
    );
    assert_eq!(rows_naming(&store, gone.clone()), before);
    assert!(password_of(&secrets, gone).is_some());
}

#[test]
fn removing_an_account_forgets_every_slot_of_it_through_delete_account() {
    use account_core::SecretText;
    let secrets = crate::secrets::Vault::in_memory();
    let store = two_accounts(&secrets);
    let gone = account_of(&store, GONE);
    let kept = account_of(&store, KEPT);
    let purposes = [
        crate::secrets::Slot::OutgoingPassword,
        crate::secrets::Slot::IncomingPassword,
        crate::secrets::Slot::ContactsPassword,
    ];
    for account in [&gone, &kept] {
        for purpose in &purposes {
            secrets
                .blocking_set(
                    &crate::secrets::Entry::new(account, *purpose),
                    &Credential::Password(SecretText::new("x")),
                )
                .unwrap();
        }
    }

    block_on(remove(&store, &secrets, gone.clone())).unwrap();

    for purpose in [crate::secrets::Slot::IncomingPassword]
        .into_iter()
        .chain(purposes.iter().copied())
    {
        let key = |account: &AccountId| crate::secrets::Entry::new(account, purpose);
        assert!(secrets.blocking_get(&key(&gone)).is_err(), "{purpose:?}");
        assert!(secrets.blocking_get(&key(&kept)).is_ok(), "{purpose:?}");
    }
}
