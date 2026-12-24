//! `add_with_password` puts the password in the credential store it is handed and nowhere else.

use crate::Environment;
use crate::account::{Credentials, add_with_password};
use crate::secrets::ClientRegistry;
use crate::secrets::Credential;
use crate::secrets::SecretText;
use crate::support_tests::{now, pop3};
use mail_domain::AccountId;
use mail_logic::account::Outcome;
use mail_logic::password::Password;
use mail_store::Store;

const SECRET: &str = "hunter2-correct-horse";

async fn account_of(store: &Store, address: &str) -> AccountId {
    let mut read = store.read().await.unwrap();
    mail_store::account::by_address(&mut read, address)
        .await
        .unwrap()
        .expect("the account")
        .id
}

/// Every text column of every table, joined: where a password written to SQLite would be.
async fn everything_in(store: &Store) -> String {
    mail_store::testing::all_text(store).await
}

#[tokio::test]
async fn add_with_password_keeps_the_password_in_the_store_it_is_handed_and_nowhere_else() {
    let (_dir, store) = mail_store::testing::open().await;
    let secrets = crate::secrets::Vault::in_memory();
    let password = Password::new(SECRET.to_owned());
    let said = add_with_password(
        &store,
        "s1234567@example.edu",
        Some(&pop3(Some("s1234567"))),
        false,
        false,
        now(),
        Credentials {
            password: Some(&password),
            saved: &ClientRegistry::default(),
            secrets: &secrets,
            environment: &Environment::default(),
            on_url: &|url| panic!("a password account asked for a browser: {url}"),
            signed: None,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(
            &said.outcome,
            Outcome::PasswordStored { bearer: false, login, .. } if login == "s1234567"
        ),
        "{said:?}"
    );
    assert!(
        !format!("{said:?}").contains(SECRET),
        "the password was in what add said"
    );

    let account = account_of(&store, "s1234567@example.edu").await;
    for purpose in [
        crate::secrets::Slot::IncomingPassword,
        crate::secrets::Slot::OutgoingPassword,
    ] {
        let kept = secrets
            .get(&crate::secrets::Entry::new(&account, purpose))
            .await
            .unwrap();
        assert_eq!(
            kept,
            Credential::Password(SecretText::new(SECRET.to_owned())),
            "{purpose:?}"
        );
    }
    assert!(
        !everything_in(&store).await.contains(SECRET),
        "the password reached SQLite"
    );
}

#[tokio::test]
async fn no_password_stores_nothing_and_says_so() {
    let (_dir, store) = mail_store::testing::open().await;
    let secrets = crate::secrets::Vault::in_memory();
    let empty = Password::default();
    for password in [None, Some(&empty)] {
        let said = add_with_password(
            &store,
            "s1234567@example.edu",
            Some(&pop3(Some("s1234567"))),
            false,
            false,
            now(),
            Credentials {
                password,
                saved: &ClientRegistry::default(),
                secrets: &secrets,
                environment: &Environment::default(),
                on_url: &|url| panic!("a password account asked for a browser: {url}"),
                signed: None,
            },
        )
        .await
        .unwrap();
        assert!(
            matches!(&said.outcome, Outcome::PasswordMissing { .. }),
            "{said:?}"
        );
    }
    let account = account_of(&store, "s1234567@example.edu").await;
    assert!(
        secrets
            .get(&crate::secrets::Entry::new(
                &account,
                crate::secrets::Slot::IncomingPassword
            ))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_jmap_bearer_token_goes_where_a_password_would_and_the_plan_says_bearer() {
    // The window's path: the token handed over in `Credentials`, `HttpAuth::Bearer` named in
    // the setup, and no environment variable read.
    let (_dir, store) = mail_store::testing::open().await;
    let secrets = crate::secrets::Vault::in_memory();
    let token = Password::new(SECRET.to_owned());
    let said = add_with_password(
        &store,
        "me@example.test",
        Some(&mail_logic::account::Setup::Jmap {
            session: Some("https://jmap.example.test/.well-known/jmap".to_owned()),
            login: None,
            auth: mail_domain::HttpAuth::Bearer,
        }),
        false,
        false,
        now(),
        Credentials {
            password: Some(&token),
            saved: &ClientRegistry::default(),
            secrets: &secrets,
            environment: &Environment::default(),
            on_url: &|url| panic!("a JMAP account asked for a browser: {url}"),
            signed: None,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(&said.outcome, Outcome::PasswordStored { bearer: true, .. }),
        "{said:?}"
    );
    assert!(!format!("{said:?}").contains(SECRET));
    let account = account_of(&store, "me@example.test").await;
    let kept = secrets
        .get(&crate::secrets::Entry::new(
            &account,
            crate::secrets::Slot::IncomingPassword,
        ))
        .await
        .unwrap();
    assert_eq!(
        kept,
        Credential::Password(SecretText::new(SECRET.to_owned()))
    );
    let plan: mail_domain::AccountPlan = {
        let mut read = store.read().await.unwrap();
        mail_store::account::get(&mut read, &account)
            .await
            .unwrap()
            .expect("the account")
            .plan
    };
    assert!(matches!(
        plan.incoming,
        mail_domain::Incoming::Jmap {
            auth: mail_domain::HttpAuth::Bearer,
            ..
        }
    ));
    assert!(
        !everything_in(&store).await.contains(SECRET),
        "the token reached SQLite"
    );
}

#[tokio::test]
async fn a_credential_a_sign_in_already_made_is_filed_without_asking_for_a_browser_again() {
    let (_dir, store) = mail_store::testing::open().await;
    let secrets = crate::secrets::Vault::in_memory();
    let saved = crate::secrets::clients::registry_of(vec![
        crate::secrets::clients::entry(
            &mail_domain::OAuthIssuer::Google,
            "client-id",
            Some("client-secret"),
        )
        .unwrap(),
    ]);
    let signed = Credential::Password(SecretText::new("refresh-token"));
    let said = add_with_password(
        &store,
        "ada@gmail.com",
        None,
        false,
        false,
        now(),
        Credentials {
            password: None,
            saved: &saved,
            secrets: &secrets,
            environment: &Environment::default(),
            on_url: &|url| panic!("the sign-in was made already, and asked for a browser: {url}"),
            signed: Some(&signed),
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(&said.outcome, Outcome::SignedIn { .. }),
        "{said:?}"
    );
    let account = account_of(&store, "ada@gmail.com").await;
    let kept = secrets
        .get(&crate::secrets::Entry::new(
            &account,
            crate::secrets::Slot::IncomingPassword,
        ))
        .await
        .unwrap();
    assert_eq!(kept, signed);
}
