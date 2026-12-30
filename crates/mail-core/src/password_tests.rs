//! `add_with_password` puts the password in the credential store it is handed and nowhere else.

use crate::Environment;
use crate::account::{Credentials, add_with_password};
use crate::support_tests::{now, pop3};
use mail_auth::ClientRegistry;
use mail_auth::Credential;
use mail_auth::SecretText;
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
    let secrets = mail_auth::Vault::in_memory();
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
        mail_auth::Slot::IncomingPassword,
        mail_auth::Slot::OutgoingPassword,
    ] {
        let kept = secrets
            .get(&mail_auth::Entry::new(&account, purpose))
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
    let secrets = mail_auth::Vault::in_memory();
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
            .get(&mail_auth::Entry::new(
                &account,
                mail_auth::Slot::IncomingPassword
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
    let secrets = mail_auth::Vault::in_memory();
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
        .get(&mail_auth::Entry::new(
            &account,
            mail_auth::Slot::IncomingPassword,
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
    let secrets = mail_auth::Vault::in_memory();
    let saved = mail_auth::clients::registry_of(vec![
        mail_auth::clients::entry(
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
        .get(&mail_auth::Entry::new(
            &account,
            mail_auth::Slot::IncomingPassword,
        ))
        .await
        .unwrap();
    assert_eq!(kept, signed);
}

/// A Microsoft account keeps a Graph token beside its sign-in, renewed with a refresh token of its
/// own, which only the client it was issued to may spend. A new sign-in, perhaps with another
/// client, lets go of it: the token is minted again from the sign-in just made.
#[tokio::test]
async fn signing_a_microsoft_account_in_again_mints_its_graph_token_from_the_new_sign_in() {
    let (_dir, store) = mail_store::testing::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let (saved, spent) = token_endpoint("new-refresh").await;
    let token = |of: &str| Credential::OAuth {
        access: SecretText::new(format!("{of}-access")),
        refresh: SecretText::new(format!("{of}-refresh")),
        expires_at: now() - jiff::SignedDuration::from_hours(1),
        granted: None,
    };
    let signed = token("new");
    let environment = Environment::default();
    let sign_in = || {
        crate::account::add_receiving(
            &store,
            crate::account::Requested {
                address: "me@firm.example",
                manual: None,
                microsoft: true,
                graph: false,
                receive: crate::account::Receive::Graph,
            },
            now(),
            Credentials {
                password: None,
                saved: &saved,
                secrets: &secrets,
                environment: &environment,
                on_url: &|url| panic!("asked for a browser: {url}"),
                signed: Some(&signed),
            },
        )
    };
    let account = sign_in().await.unwrap().account;
    let graph = mail_auth::Entry::new(&account, mail_auth::Slot::OutgoingPassword);
    secrets.set(&graph, &token("old")).await.unwrap();

    let again = sign_in().await.unwrap();

    assert!(
        matches!(
            &again.outcome,
            Outcome::SignedIn {
                graph: Some(mail_logic::account::GraphSetup::ReadAndSend),
                ..
            }
        ),
        "{again:?}"
    );
    let kept = secrets.get(&graph).await.unwrap();
    assert!(
        matches!(&kept, Credential::OAuth { access, .. } if access.expose() == "minted"),
        "the old Graph token is still kept"
    );
    assert_eq!(*spent.lock().unwrap(), ["new-refresh", "new-refresh"]);
}

/// A Microsoft client whose issuer takes the refresh token `accepts` and refuses any other, as one
/// issued to another client is refused, and the refresh tokens it was handed.
async fn token_endpoint(
    accepts: &'static str,
) -> (
    ClientRegistry,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let spent = std::sync::Arc::<std::sync::Mutex<Vec<String>>>::default();
    let seen = spent.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut reader = tokio::io::BufReader::new(socket);
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                if line.trim_end().is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).await.unwrap();
            let refresh = url::form_urlencoded::parse(&body)
                .find(|(name, _)| name == "refresh_token")
                .map(|(_, value)| value.into_owned())
                .expect("a refresh token");
            let (status, answer) = if refresh == accepts {
                (
                    "200 OK",
                    r#"{"access_token":"minted","token_type":"Bearer","expires_in":3600}"#,
                )
            } else {
                ("400 Bad Request", r#"{"error":"invalid_grant"}"#)
            };
            seen.lock().unwrap().push(refresh);
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{answer}",
                answer.len()
            );
            reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let client = mail_auth::OAuthClient {
        endpoints: mail_auth::oauth::Endpoints::parse(
            &format!("{at}/authorize"),
            &format!("{at}/token"),
        )
        .unwrap(),
        ..mail_auth::clients::entry(&mail_domain::OAuthIssuer::Microsoft, "client-id", None)
            .unwrap()
    };
    (mail_auth::clients::registry_of(vec![client]), spent)
}

/// Microsoft's no to the Graph token of an account that reads through Graph is told as what it
/// is: reading and sending are both refused, not sending alone.
#[tokio::test]
async fn a_refused_graph_token_says_what_it_refused() {
    let (_dir, store) = mail_store::testing::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let (saved, _) = token_endpoint("another").await;
    let signed = Credential::OAuth {
        access: SecretText::new("access".to_owned()),
        refresh: SecretText::new("refresh".to_owned()),
        expires_at: now() + jiff::SignedDuration::from_hours(1),
        granted: None,
    };
    let added = crate::account::add_receiving(
        &store,
        crate::account::Requested {
            address: "me@firm.example",
            manual: None,
            microsoft: true,
            graph: false,
            receive: crate::account::Receive::Graph,
        },
        now(),
        Credentials {
            password: None,
            saved: &saved,
            secrets: &secrets,
            environment: &Environment::default(),
            on_url: &|url| panic!("asked for a browser: {url}"),
            signed: Some(&signed),
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(
            &added.outcome,
            Outcome::SignedIn {
                graph: Some(mail_logic::account::GraphSetup::Refused {
                    reach: mail_domain::GraphReach::ReadAndSend,
                    ..
                }),
                ..
            }
        ),
        "{added:?}"
    );
    assert!(added.outcome.graph_refused().is_some(), "{added:?}");
}

/// Whichever way a browser sign-in was made, filing it keeps it and lets go of the Graph token
/// an earlier one minted.
#[tokio::test]
async fn filing_a_sign_in_lets_go_of_the_graph_token_before_it() {
    let (_dir, store) = mail_store::testing::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let account = mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(7));
    let mail_logic::account::Setup::Pop3(manual) = pop3(None) else {
        panic!("a POP3 setup")
    };
    let mut plan = mail_domain::presets::manual_pop3("ada@example.test", &manual).plan;
    plan.outgoing = mail_domain::Outgoing::Graph;
    let graph = mail_auth::Entry::new(&account, mail_auth::Slot::OutgoingPassword);
    let old = Credential::Password(SecretText::new("old".to_owned()));
    secrets.set(&graph, &old).await.unwrap();
    let signed = Credential::Password(SecretText::new("new".to_owned()));

    crate::account::file_sign_in(&store, &secrets, &account, &plan, &signed, now())
        .await
        .unwrap();

    assert!(secrets.get(&graph).await.is_err());
    let incoming = mail_auth::Entry::new(&account, mail_auth::Slot::IncomingPassword);
    assert_eq!(secrets.get(&incoming).await.unwrap(), signed);
}
