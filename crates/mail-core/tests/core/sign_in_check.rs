//! `sync::check_sign_in`: the sign-in an account is added with, tried against its server while
//! the person is still at the form, so a wrong user name or password is said there, in the
//! server's words, and not found at the first sync as "sign in again".
//!
//! The server is a `TcpListener` in this process speaking just enough POP3 to take or refuse a
//! login. Nothing here reaches a real server or a keyring.

use crate::support::{account, now};
use mail_auth::{Credential, SecretText};
use mail_core::CoreError;
use mail_core::Store;
use mail_core::fixtures::{in_write, seed};
use mail_core::sync::check_sign_in;
use mail_domain::*;
use mail_store::account::{self, NewAccount};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// A POP3 server that takes the user `ada` with the password `right` and refuses any other
/// login with the reply a server gives. The port it listens on.
async fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (read, mut write) = sock.into_split();
                let mut lines = BufReader::new(read).lines();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = write.write_all(b"+OK ready\r\n").await;
                let mut user = String::new();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut words = line.split_whitespace();
                    let verb = words.next().unwrap_or("").to_ascii_uppercase();
                    let arg = words.next().unwrap_or("").to_owned();
                    let reply: &str = match verb.as_str() {
                        "CAPA" => "+OK\r\nUSER\r\nTOP\r\nUIDL\r\n.\r\n",
                        "USER" => {
                            user = arg;
                            "+OK\r\n"
                        }
                        "PASS" if user == "ada" && arg == "right" => "+OK welcome\r\n",
                        "PASS" => "-ERR [AUTH] Authentication failed.\r\n",
                        // `ada` and `right`, as SASL PLAIN writes them.
                        "AUTH" if line.ends_with("AGFkYQByaWdodA==") => "+OK welcome\r\n",
                        "AUTH" => "-ERR [AUTH] Authentication failed.\r\n",
                        "QUIT" => {
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "the fake server's client may have hung up first"
                            )]
                            let _ = write.write_all(b"+OK bye\r\n").await;
                            return;
                        }
                        _ => "-ERR unknown\r\n",
                    };
                    if write.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

/// A POP3 maildrop on `port` of this machine.
fn on_port(port: u16) -> Incoming {
    // Plaintext because this is loopback to a server in this process.
    Incoming::Pop3 {
        endpoint: Endpoint {
            host: "127.0.0.1".to_owned(),
            port,
            tls: Tls::Plaintext,
        },
        leave: LeaveOnServer::Keep,
    }
}

/// A store holding one POP3 account on `port` that signs in as `username`, and secrets holding
/// `password` for it. Keep the folder as long as the store.
async fn added(
    port: u16,
    username: Username,
    password: &str,
) -> (TempDir, Arc<Store>, mail_auth::Vault) {
    added_on(on_port(port), username, password).await
}

/// An account that reads from `incoming` and signs in as `username`.
fn preset(incoming: Incoming, username: Username) -> presets::Preset {
    let manual = presets::ManualPop3 {
        pop3: mail_domain::Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 110,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 1,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let mut preset = presets::manual_pop3("ada@example.test", &manual);
    preset.plan.incoming = incoming;
    preset.plan.auth = AuthPlan::Password {
        username,
        sasl: Vec::new(),
    };
    preset
}

/// [`added`], with `incoming` as the account's incoming server.
async fn added_on(
    incoming: Incoming,
    username: Username,
    password: &str,
) -> (TempDir, Arc<Store>, mail_auth::Vault) {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    let preset = preset(incoming, username);
    in_write!(store, |write| account::put(
        &mut write,
        &NewAccount {
            id: &account(),
            plan: &preset.plan,
            caps: Some(&preset.expected_caps),
            at: now(),
        },
    )
    .await
    .unwrap());
    let secrets: mail_auth::Vault = mail_auth::Vault::in_memory();
    secrets
        .set(
            &mail_auth::Entry::new(&account(), mail_auth::Slot::IncomingPassword),
            &Credential::Password(SecretText::new(password.to_owned())),
        )
        .await
        .unwrap();
    (dir, store, secrets)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_login_the_server_takes_passes() {
    let port = serve().await;
    let (_dir, store, secrets) = added(port, Username::Literal("ada".to_owned()), "right").await;
    check_sign_in(
        &store,
        &crate::support::accounts(&store).await,
        "ada@example.test",
        secrets,
        now(),
    )
    .await
    .expect("the server takes this login");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_password_is_refused_in_the_servers_words() {
    let port = serve().await;
    let (_dir, store, secrets) = added(port, Username::Literal("ada".to_owned()), "wrong").await;
    let refused = check_sign_in(
        &store,
        &crate::support::accounts(&store).await,
        "ada@example.test",
        secrets,
        now(),
    )
    .await
    .expect_err("the server refuses this password");
    let said = refused.to_string();
    assert!(
        matches!(
            refused,
            CoreError::Sync(mail_core::sync::SyncError::SignInRefused { .. })
        ),
        "{said}"
    );
    assert!(said.contains("127.0.0.1"), "names the server: {said}");
    assert!(
        said.contains("as ada:"),
        "names the user name tried: {said}"
    );
    assert!(
        said.contains("Authentication failed"),
        "the server's words: {said}"
    );
    assert!(
        !said.contains("without the part after the @"),
        "a name with no @ is not told to drop one: {said}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_address_as_user_name_is_told_to_try_without_the_domain() {
    let port = serve().await;
    let (_dir, store, secrets) = added(port, Username::SameAsAddress, "right").await;
    let refused = check_sign_in(
        &store,
        &crate::support::accounts(&store).await,
        "ada@example.test",
        secrets,
        now(),
    )
    .await
    .expect_err("this server wants `ada`, not the address");
    let said = refused.to_string();
    assert!(said.contains("as ada@example.test:"), "{said}");
    assert!(
        said.contains("without the part after the @"),
        "the likeliest fix is named: {said}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_nobody_listens_on_is_unreachable_not_refused() {
    // Bind and drop, so the port is one nobody answers on.
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let (_dir, store, secrets) = added(port, Username::Literal("ada".to_owned()), "right").await;
    let failed = check_sign_in(
        &store,
        &crate::support::accounts(&store).await,
        "ada@example.test",
        secrets,
        now(),
    )
    .await
    .expect_err("nothing answers");
    assert!(
        matches!(
            failed,
            CoreError::Sync(mail_core::sync::SyncError::ServerUnreachable { .. })
        ),
        "an unreachable server is not a refused login: {failed}"
    );
    assert!(failed.to_string().contains("127.0.0.1"), "{failed}");
}

/// A server that answers each protocol's greeting, refuses its upgrade to TLS, and keeps every
/// line it was sent. The port it listens on, and the lines.
async fn refusing_tls(greeting: &'static str) -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = heard.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let kept = kept.clone();
            tokio::spawn(async move {
                let (read, mut write) = sock.into_split();
                let mut lines = BufReader::new(read).lines();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = write.write_all(greeting.as_bytes()).await;
                while let Ok(Some(line)) = lines.next_line().await {
                    kept.lock().unwrap().push(line.clone());
                    let reply = match line.split_whitespace().collect::<Vec<_>>().as_slice() {
                        ["STLS"] => "-ERR no TLS here\r\n".to_owned(),
                        ["CAPA"] => "+OK\r\nUSER\r\n.\r\n".to_owned(),
                        [tag, verb] if verb.eq_ignore_ascii_case("STARTTLS") => {
                            format!("{tag} NO no TLS here\r\n")
                        }
                        [tag, ..] if !tag.starts_with(char::is_uppercase) => {
                            format!("{tag} OK\r\n")
                        }
                        _ => "+OK\r\n".to_owned(),
                    };
                    if write.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, heard)
}

/// An account whose incoming server is to be secured with STARTTLS signs in only over TLS: when
/// the server will not upgrade, the check fails and the server never hears the password.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_will_not_start_tls_never_hears_the_password() {
    for imap in [false, true] {
        let greeting = if imap {
            "* OK ready\r\n"
        } else {
            "+OK ready\r\n"
        };
        let (port, heard) = refusing_tls(greeting).await;
        let incoming = if imap {
            Incoming::Imap(Endpoint {
                host: "127.0.0.1".to_owned(),
                port,
                tls: Tls::StartTlsRequired,
            })
        } else {
            Incoming::Pop3 {
                endpoint: Endpoint {
                    host: "127.0.0.1".to_owned(),
                    port,
                    tls: Tls::StartTlsRequired,
                },
                leave: LeaveOnServer::Keep,
            }
        };
        let (_dir, store, secrets) =
            added_on(incoming, Username::Literal("ada".to_owned()), "right").await;
        check_sign_in(
            &store,
            &crate::support::accounts(&store).await,
            "ada@example.test",
            secrets,
            now(),
        )
        .await
        .expect_err("the server will not secure the connection");
        let heard = heard.lock().unwrap().clone();
        assert!(
            heard.iter().all(|line| !line.contains("right")),
            "imap {imap}: the password went out in the clear: {heard:?}"
        );
        let first = heard.first().map(String::as_str).unwrap_or("");
        assert!(
            first.ends_with("STLS") || first.ends_with("STARTTLS"),
            "imap {imap}: the upgrade was not the first thing asked: {heard:?}"
        );
    }
}

/// Adding an account, whoever asks: the command line says what the server said of the password,
/// and does not leave behind an account that cannot sign in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_is_added_only_with_a_password_its_server_takes() {
    let port = serve().await;
    let (_dir, store) = seed::open().await;
    let store = Arc::new(store);
    let secrets = mail_auth::Vault::in_memory();
    let setup = mail_logic::account::Setup::Discovered(Box::new(preset(
        on_port(port),
        Username::Literal("ada".to_owned()),
    )));
    let add = async |password: &str| {
        mail_core::Mail::new(store.clone(), tokio::runtime::Handle::current())
            .with_vault(secrets.clone())
            .with_environment(mail_core::Environment {
                password: Some(password.to_owned()),
                ..Default::default()
            })
            .accounts()
            .add(
                mail_core::account::Requested {
                    address: "ada@example.test",
                    manual: Some(&setup),
                    microsoft: false,
                    graph: false,
                    receive: mail_core::account::Receive::Usual,
                },
                &|_| {},
            )
            .await
    };
    let held = async || crate::support::accounts(&store).await;
    let refused = add("wrong").await.expect_err("the server refuses it");
    assert!(
        refused.to_string().contains("Authentication failed"),
        "{refused}"
    );
    assert!(held().await.by_address("ada@example.test").is_none());

    add("right").await.expect("the server takes it");
    assert!(held().await.by_address("ada@example.test").is_some());

    add("wrong").await.expect_err("the server refuses it");
    assert!(
        held().await.by_address("ada@example.test").is_some(),
        "one already here stays"
    );
    // As it was: the password the server takes is still the one kept.
    for slot in [
        mail_auth::Slot::IncomingPassword,
        mail_auth::Slot::OutgoingPassword,
    ] {
        let entry = mail_auth::Entry::new(&account_of(&store).await, slot);
        let kept = secrets.get(&entry);
        assert_eq!(
            kept.await.unwrap(),
            Credential::Password(SecretText::new("right".to_owned())),
            "{slot:?}"
        );
    }
}

/// The id the added account was given.
async fn account_of(store: &Store) -> AccountId {
    let mut read = store.read().await.unwrap();
    account::by_address(&mut read, "ada@example.test")
        .await
        .unwrap()
        .unwrap()
        .id
}

/// An SMTP server that greets, lists `AUTH PLAIN` and refuses every sign-in. The port it listens
/// on, and the lines it was sent.
async fn refusing_smtp() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = heard.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let kept = kept.clone();
            tokio::spawn(async move {
                let (read, mut write) = sock.into_split();
                let mut lines = BufReader::new(read).lines();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = write.write_all(b"220 ready\r\n").await;
                while let Ok(Some(line)) = lines.next_line().await {
                    kept.lock().unwrap().push(line.clone());
                    let reply = match line.split_whitespace().next() {
                        Some("EHLO") => "250-here\r\n250 AUTH PLAIN\r\n",
                        _ => "535 5.7.8 Not with that password\r\n",
                    };
                    if write.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, heard)
}

/// An account reading from `incoming` and sending through `outgoing`, both on this machine,
/// added to `store` with `password`.
async fn add_over(
    store: &Arc<Store>,
    secrets: &mail_auth::Vault,
    incoming: u16,
    outgoing: u16,
    password: &str,
) -> Result<mail_core::account::Added, CoreError> {
    let mut preset = preset(on_port(incoming), Username::Literal("ada".to_owned()));
    preset.plan.outgoing = Outgoing::Smtp(Endpoint {
        host: "127.0.0.1".to_owned(),
        port: outgoing,
        tls: Tls::Plaintext,
    });
    preset.plan.auth = AuthPlan::Password {
        username: Username::Literal("ada".to_owned()),
        sasl: vec![SaslMech::Plain],
    };
    let setup = mail_logic::account::Setup::Discovered(Box::new(preset));
    mail_core::Mail::new(store.clone(), tokio::runtime::Handle::current())
        .with_vault(secrets.clone())
        .with_environment(mail_core::Environment {
            password: Some(password.to_owned()),
            ..Default::default()
        })
        .accounts()
        .add(
            mail_core::account::Requested {
                address: "ada@example.test",
                manual: Some(&setup),
                microsoft: false,
                graph: false,
                receive: mail_core::account::Receive::Usual,
            },
            &|_| {},
        )
        .await
}

/// The password kept for the incoming server.
async fn kept_password(store: &Store, secrets: &mail_auth::Vault) -> Credential {
    let entry = mail_auth::Entry::new(&account_of(store).await, mail_auth::Slot::IncomingPassword);
    secrets.get(&entry).await.unwrap()
}

/// The server mail is sent through is asked too. Its refusal does not cost the account or the
/// password its incoming server took: the add says which one refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_password_only_the_sending_server_refuses_leaves_an_account_that_receives() {
    let incoming = serve().await;
    let (port, heard) = refusing_smtp().await;
    let (_dir, store) = seed::open().await;
    let store = Arc::new(store);
    let secrets = mail_auth::Vault::in_memory();
    // New the first time, here already the second.
    for updated in [false, true] {
        let added = add_over(&store, &secrets, incoming, port, "right")
            .await
            .expect("mail is received");
        assert_eq!(added.updated, updated);
        assert!(
            matches!(
                &added.outcome,
                mail_logic::account::Outcome::SendingRefused { why, .. }
                    if why.contains("Not with that password")
            ),
            "{added:?}"
        );
        assert_eq!(
            kept_password(&store, &secrets).await,
            Credential::Password(SecretText::new("right".to_owned()))
        );
    }
    let heard = heard.lock().unwrap().clone();
    assert!(
        heard.iter().all(|line| !line.starts_with("MAIL")),
        "{heard:?}"
    );
}

/// A sign-in that could not be tried changes nothing: an account that was here keeps the servers
/// and the password it works with, and a new account is not kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_cannot_be_asked_leaves_the_account_as_it_was() {
    let port = serve().await;
    // Bind and drop, so the port is one nobody answers on.
    let nobody = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let (_dir, store) = seed::open().await;
    let store = Arc::new(store);
    let secrets = mail_auth::Vault::in_memory();
    add_over(&store, &secrets, nobody, nobody, "right")
        .await
        .expect_err("nothing answers");
    assert!(
        crate::support::accounts(&store)
            .await
            .by_address("ada@example.test")
            .is_none()
    );

    add_over(&store, &secrets, port, nobody, "right")
        .await
        .expect("the server takes it");
    add_over(&store, &secrets, nobody, nobody, "newer")
        .await
        .expect_err("nothing answers");
    assert_eq!(
        kept_password(&store, &secrets).await,
        Credential::Password(SecretText::new("right".to_owned()))
    );
    let accounts = crate::support::accounts(&store).await;
    let kept = accounts.by_address("ada@example.test").unwrap();
    let served = kept.plan.incoming.server().unwrap();
    assert_eq!(served.port, port, "the server it works with");
}
