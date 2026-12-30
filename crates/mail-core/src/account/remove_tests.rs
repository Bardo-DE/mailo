//! Removing an account forgets its sign-in and every row that names it, and nothing else; when
//! it cannot, nothing at all.

use super::{RemoveError, remove, remove_within};
use crate::account::{Credentials, add_with_password};
use crate::runtime::turn::turn;
use crate::support_tests::{now, pop3};
use mail_auth::ClientRegistry;
use mail_auth::Credential;
use mail_domain::AccountId;
use mail_domain::id::new_account_id;
use mail_logic::password::Password;
use mail_store::{Store, testing};
use std::time::Duration;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const KEPT: &str = "kept@example.edu";
const GONE: &str = "gone@example.edu";

/// A store with two password accounts, each with a label of its own, and the keyring holding
/// both passwords.
async fn two_accounts(secrets: &mail_auth::Vault) -> (TempDir, Store) {
    let (dir, store) = testing::open().await;
    for address in [KEPT, GONE] {
        let password = Password::new(format!("{address}-secret"));
        add_with_password(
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
        )
        .await
        .unwrap();
        let account = account_of(&store, address).await;
        let mut write = store.write().await.unwrap();
        mail_store::label::create(&mut write, &account, "travel")
            .await
            .unwrap();
        write.commit().await.unwrap();
    }
    (dir, store)
}

async fn account_of(store: &Store, address: &str) -> AccountId {
    let mut read = store.read().await.unwrap();
    mail_store::account::by_address(&mut read, address)
        .await
        .unwrap()
        .expect("the account")
        .id
}

/// How many rows name `account`: its own, its identities, its labels and its folders.
async fn rows_naming(store: &Store, account: &AccountId) -> usize {
    let mut read = store.read().await.unwrap();
    let own = mail_store::account::get(&mut read, account).await.unwrap();
    let identities = mail_store::account::identities(&mut read, account)
        .await
        .unwrap();
    let labels = mail_store::label::list(&mut read, account).await.unwrap();
    let folders = mail_store::folder::list(&mut read, account).await.unwrap();
    usize::from(own.is_some()) + identities.len() + labels.len() + folders.len()
}

async fn password_of(secrets: &mail_auth::Vault, account: &AccountId) -> Option<Credential> {
    secrets
        .get(&mail_auth::Entry::new(
            account,
            mail_auth::Slot::IncomingPassword,
        ))
        .await
        // an absent or unreadable password is the same answer to these tests: there is none
        .ok()
}

#[tokio::test]
async fn removing_an_account_forgets_its_sign_in_and_every_row_naming_it_and_nothing_else() {
    let secrets = mail_auth::Vault::in_memory();
    let (_dir, store) = two_accounts(&secrets).await;
    let gone = account_of(&store, GONE).await;
    let kept = account_of(&store, KEPT).await;
    assert!(
        rows_naming(&store, &gone).await >= 3,
        "the fixture has nothing to remove"
    );
    let before = rows_naming(&store, &kept).await;

    let removed = remove(&store, &secrets, gone.clone()).await.unwrap();

    assert_eq!(removed.address, GONE);
    assert_eq!(rows_naming(&store, &gone).await, 0);
    assert_eq!(password_of(&secrets, &gone).await, None);
    assert_eq!(rows_naming(&store, &kept).await, before);
    assert!(password_of(&secrets, &kept).await.is_some());
}

#[tokio::test]
async fn an_account_already_removed_is_unknown() {
    let secrets = mail_auth::Vault::in_memory();
    let (_dir, store) = two_accounts(&secrets).await;
    let gone = account_of(&store, GONE).await;
    remove(&store, &secrets, gone.clone()).await.unwrap();
    for account in [gone, new_account_id()] {
        assert!(matches!(
            remove(&store, &secrets, account).await,
            Err(RemoveError::Unknown)
        ));
    }
}

#[tokio::test]
async fn the_account_that_keeps_mail_here_is_refused_and_kept() {
    let secrets = mail_auth::Vault::in_memory();
    let (_dir, store) = two_accounts(&secrets).await;
    let local = crate::account::local(&store, now()).await.unwrap();
    assert!(matches!(
        remove(&store, &secrets, local.clone()).await,
        Err(RemoveError::Local)
    ));
    assert!(rows_naming(&store, &local).await > 0);
}

#[tokio::test]
async fn a_keyring_that_will_not_forget_stops_the_removal_with_nothing_deleted() {
    // A keyring that is locked: it reads, and refuses to forget anything.
    let secrets = mail_auth::Vault::locked_on_delete();
    let (_dir, store) = two_accounts(&secrets).await;
    let gone = account_of(&store, GONE).await;
    let before = rows_naming(&store, &gone).await;

    let refused = remove(&store, &secrets, gone.clone()).await;

    assert!(
        matches!(&refused, Err(RemoveError::Keyring(said)) if said.contains("locked")),
        "{refused:?}"
    );
    assert_eq!(rows_naming(&store, &gone).await, before);
    assert!(password_of(&secrets, &gone).await.is_some());
}

#[tokio::test]
async fn removing_an_account_forgets_every_slot_of_it_through_delete_account() {
    use mail_auth::SecretText;
    let secrets = mail_auth::Vault::in_memory();
    let (_dir, store) = two_accounts(&secrets).await;
    let gone = account_of(&store, GONE).await;
    let kept = account_of(&store, KEPT).await;
    let purposes = [
        mail_auth::Slot::OutgoingPassword,
        mail_auth::Slot::IncomingPassword,
        mail_auth::Slot::ContactsPassword,
    ];
    for account in [&gone, &kept] {
        for purpose in &purposes {
            secrets
                .set(
                    &mail_auth::Entry::new(account, *purpose),
                    &Credential::Password(SecretText::new("x")),
                )
                .await
                .unwrap();
        }
    }

    remove(&store, &secrets, gone.clone()).await.unwrap();

    for purpose in [mail_auth::Slot::IncomingPassword]
        .into_iter()
        .chain(purposes.iter().copied())
    {
        let key = |account: &AccountId| mail_auth::Entry::new(account, purpose);
        assert!(secrets.get(&key(&gone)).await.is_err(), "{purpose:?}");
        assert!(secrets.get(&key(&kept)).await.is_ok(), "{purpose:?}");
    }
}

#[tokio::test]
async fn removing_an_account_forgets_the_passwords_of_its_address_books() {
    use crate::contacts::sources::{new_id, new_source, secret_key};
    use mail_auth::SecretText;
    use mail_store::contact::{self, SourceKind};
    let secrets = mail_auth::Vault::in_memory();
    let (_dir, store) = two_accounts(&secrets).await;
    let gone = account_of(&store, GONE).await;
    let source = new_source(
        new_id(),
        SourceKind::Server {
            url: "https://dav.example.test/".to_owned(),
            account: Some(gone.clone()),
            login: Some("ada".to_owned()),
        },
    );
    let key = secret_key(&source.id).unwrap();
    secrets
        .set(&key, &Credential::Password(SecretText::new("x")))
        .await
        .unwrap();
    let mut write = store.write().await.unwrap();
    contact::put_source(&mut write, &source).await.unwrap();
    write.commit().await.unwrap();

    remove(&store, &secrets, gone).await.unwrap();

    assert!(secrets.get(&key).await.is_err());
}

/// A message on its way holds the account's turn: the removal waits for it, and is not said to
/// have happened while it could still go out.
#[tokio::test]
async fn removing_an_account_waits_for_the_message_being_sent_from_it() {
    let secrets = mail_auth::Vault::in_memory();
    let (_dir, store) = two_accounts(&secrets).await;
    let gone = account_of(&store, GONE).await;
    let cancel = CancellationToken::new();
    let sending = turn(&store, &gone, &cancel).await.unwrap();

    let mut removing = std::pin::pin!(remove(&store, &secrets, gone.clone()));
    assert!(
        tokio::time::timeout(Duration::from_millis(200), &mut removing)
            .await
            .is_err()
    );
    assert!(rows_naming(&store, &gone).await > 0);
    assert!(password_of(&secrets, &gone).await.is_some());

    drop(sending);
    assert_eq!(removing.await.unwrap().address, GONE);
    assert_eq!(rows_naming(&store, &gone).await, 0);
}

#[tokio::test]
async fn a_removal_that_outwaits_its_patience_removes_nothing() {
    let secrets = mail_auth::Vault::in_memory();
    let (_dir, store) = two_accounts(&secrets).await;
    let gone = account_of(&store, GONE).await;
    let before = rows_naming(&store, &gone).await;
    let cancel = CancellationToken::new();
    let _sending = turn(&store, &gone, &cancel).await.unwrap();

    let refused = remove_within(&store, &secrets, gone.clone(), Duration::from_millis(50)).await;

    assert!(matches!(refused, Err(RemoveError::Sending)), "{refused:?}");
    assert_eq!(rows_naming(&store, &gone).await, before);
    assert!(password_of(&secrets, &gone).await.is_some());
}
