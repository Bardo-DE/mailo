//! Signing in straight in the browser (`account::sign_in_with`), against an issuer in this
//! process: its token endpoint and the profile it names the account by. The "browser" is a thread
//! that answers the sign-in page by calling the loopback listener back, as a browser sent back by
//! the issuer does.

use mail_auth::Credential;

use mail_auth::clients::Whose;
use mail_auth::{ClientRegistry, OAuthClient};
use mail_core::account::{Direct, sign_in_with};
use mail_core::client::account::SignInError;
use mail_core::client::contacts::{Ask, ConsentError};
use mail_core::fixtures::{in_read, seed};
use mail_core::{Environment, Store};
use mail_domain::AccountId;
use mail_domain::AuthPlan;
use mail_domain::OAuthIssuer;
use mail_domain::providers::Providers;
use mail_logic::account::Mode;
use mail_logic::account::WAIT;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const GRANT: &str =
    r#"{"access_token":"a1","refresh_token":"r1","token_type":"Bearer","expires_in":1800}"#;

/// What the issuer was asked: each request's line (`POST /token`) and its body.
type Asked = Arc<Mutex<Vec<(String, String)>>>;

/// An issuer on a port of this machine: a token endpoint that grants every request, Google's
/// userinfo and Graph's `/me`, each naming `address`: for `/me`, the mail address and the login
/// name with a space between when they differ.
async fn issuer(address: &'static str) -> (u16, Asked) {
    issuer_granting(address, GRANT).await
}

/// [`issuer`], its token endpoint answering `grant`.
async fn issuer_granting(address: &'static str, grant: &'static str) -> (u16, Asked) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked: Asked = Arc::default();
    let recording = asked.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let asked = recording.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(sock);
                let mut first = String::new();
                reader.read_line(&mut first).await.unwrap();
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    let line = line.trim_end().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).await.unwrap();
                let request: String = first
                    .split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ");
                asked
                    .lock()
                    .unwrap()
                    .push((request.clone(), String::from_utf8_lossy(&body).into_owned()));
                let answer = if request.starts_with("POST /token") {
                    grant.to_owned()
                } else if request.starts_with("GET /userinfo") {
                    format!(r#"{{"email":"{address}"}}"#)
                } else if let Some((mail, login)) = address.split_once(' ') {
                    format!(r#"{{"mail":"{mail}","userPrincipalName":"{login}"}}"#)
                } else {
                    format!(r#"{{"mail":null,"userPrincipalName":"{address}"}}"#)
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = reader.get_mut().write_all(reply.as_bytes()).await;
            });
        }
    });
    (port, asked)
}

/// The OAuth client for `issuer`, its endpoints the ones on `port`.
fn client(issuer: OAuthIssuer, port: u16) -> OAuthClient {
    let whose = match &issuer {
        OAuthIssuer::Microsoft => Whose::Graph(format!("http://127.0.0.1:{port}/me")),
        _ => Whose::Userinfo(format!("http://127.0.0.1:{port}/userinfo")),
    };
    OAuthClient {
        whose,
        endpoints: mail_auth::oauth::Endpoints::parse(
            &format!("http://127.0.0.1:{port}/authorize"),
            &format!("http://127.0.0.1:{port}/token"),
        )
        .unwrap(),
        ..mail_auth::clients::entry(&issuer, "client-id", None).unwrap()
    }
}

/// Every account of `store`, oldest first.
async fn accounts_of(store: &Store) -> Vec<mail_store::account::StoredAccount> {
    in_read!(store, |read| mail_store::account::list(&mut read)
        .await
        .unwrap())
}

/// A query parameter of the sign-in page's address.
fn param(url: &str, name: &str) -> String {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .unwrap()
}

/// A browser that records the page it is asked to open and, when `back` names one, comes back
/// to the loopback with it (`{state}` standing for the real one).
fn browser(
    opened: Arc<Mutex<Vec<String>>>,
    back: Option<&'static str>,
) -> impl Fn(&str) -> std::io::Result<()> {
    move |url: &str| {
        opened.lock().unwrap().push(url.to_owned());
        if let Some(back) = back {
            let state = param(url, "state");
            let port = url::Url::parse(&param(url, "redirect_uri"))
                .unwrap()
                .port()
                .unwrap();
            std::thread::spawn(move || {
                let target = back.replace("{state}", &state);
                let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(sock, "GET {target} HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = sock.read_to_end(&mut Vec::new());
            });
        }
        Ok(())
    }
}

/// A cancel that never comes.
async fn never() {
    std::future::pending::<()>().await
}

#[tokio::test]
async fn signing_in_with_google_opens_the_page_once_and_adds_the_account_it_names() {
    let (port, asked) = issuer("you@example.test").await;
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Google, port)]);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let browse = browser(opened.clone(), Some("/?code=the-code&state={state}"));
    let added = sign_in_with(
        OAuthIssuer::Google,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &secrets,
            saved: &saved,
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await
    .expect("the account is added");

    assert_eq!(added.address, "you@example.test");
    let opened = opened.lock().unwrap().clone();
    assert_eq!(opened.len(), 1, "the page is opened once: {opened:?}");
    assert!(
        opened[0].starts_with(&format!("http://127.0.0.1:{port}/authorize?")),
        "{}",
        opened[0]
    );
    assert!(param(&opened[0], "scope").contains("https://mail.google.com/"));

    // Kept as a Google account with its sign-in in the store of secrets, under its own id.
    let stored = in_read!(store, |read| mail_store::account::by_address(
        &mut read,
        "you@example.test"
    )
    .await
    .unwrap())
    .expect("the account is stored");
    assert!(matches!(
        stored.plan.auth,
        AuthPlan::OAuth {
            issuer: mail_domain::OAuthIssuer::Google,
            ..
        }
    ));
    assert_eq!(stored.id, added.account);
    assert!(signed_in(&secrets, added.account).await);

    // The code was exchanged once, and the profile read with the sign-in's own token.
    let asked = asked.lock().unwrap();
    let requests: Vec<&str> = asked.iter().map(|(request, _)| request.as_str()).collect();
    assert_eq!(requests, ["POST /token", "GET /userinfo"]);
    assert!(asked[0].1.contains("code=the-code"), "{}", asked[0].1);
}

#[tokio::test]
async fn a_microsoft_sign_in_reads_the_address_from_graph_with_a_profile_token() {
    let (port, asked) = issuer("you@example.test").await;
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Microsoft, port)]);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let browse = browser(opened.clone(), Some("/?code=c&state={state}"));
    let added = sign_in_with(
        OAuthIssuer::Microsoft,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &secrets,
            saved: &saved,
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await
    .expect("the account is added");
    assert_eq!(added.address, "you@example.test");
    // The page asks for the profile beside the mail permissions, all of them Graph's.
    let scope = param(&opened.lock().unwrap()[0], "scope");
    assert!(scope.contains("User.Read"), "{scope}");
    assert!(scope.contains("Mail.ReadWrite"), "{scope}");
    assert!(!scope.contains("outlook.office.com"), "{scope}");
    let stored = in_read!(store, |read| mail_store::account::by_address(
        &mut read,
        "you@example.test"
    )
    .await
    .unwrap())
    .expect("the account is stored");
    assert_eq!(
        stored.plan.incoming,
        mail_domain::Incoming::Graph,
        "a Microsoft account reads through Graph"
    );
    let asked = asked.lock().unwrap();
    let requests: Vec<&str> = asked.iter().map(|(request, _)| request.as_str()).collect();
    // The code, the profile token and the profile, then the Graph token the account reads with.
    assert_eq!(
        requests,
        ["POST /token", "POST /token", "GET /me", "POST /token"]
    );
    assert!(
        asked[1].1.contains("grant_type=refresh_token"),
        "{}",
        asked[1].1
    );
}

#[tokio::test]
async fn closing_the_page_in_the_browser_is_a_cancelled_sign_in_and_adds_nothing() {
    let (port, asked) = issuer("you@example.test").await;
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Google, port)]);
    let browse = browser(Arc::default(), Some("/?error=access_denied&state={state}"));
    let ended = sign_in_with(
        OAuthIssuer::Google,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &secrets,
            saved: &saved,
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await;
    assert_eq!(ended, Err(SignInError::Declined));
    assert_eq!(ended.unwrap_err().to_string(), "Sign-in cancelled");
    assert!(accounts_of(&store).await.is_empty());
    assert!(asked.lock().unwrap().is_empty(), "nothing was exchanged");
}

#[tokio::test]
async fn no_client_for_the_issuer_opens_no_page() {
    // No client at hand: a registry without one, on purpose.
    let (_dir, store) = seed::open().await;
    let opened = Arc::new(Mutex::new(Vec::new()));
    let browse = browser(opened.clone(), None);
    let ended = sign_in_with(
        OAuthIssuer::Google,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &mail_auth::Vault::in_memory(),
            saved: &mail_auth::ClientRegistry::default(),
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await;
    assert_eq!(ended, Err(SignInError::NoClient(OAuthIssuer::Google)));
    assert!(opened.lock().unwrap().is_empty());
}

#[tokio::test]
async fn nobody_coming_back_ends_at_the_deadline() {
    let (_dir, store) = seed::open_paused().await;
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Google, 9)]);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let browse = browser(opened.clone(), None);
    let started = tokio::time::Instant::now();
    let ended = sign_in_with(
        OAuthIssuer::Google,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &mail_auth::Vault::in_memory(),
            saved: &saved,
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await;
    assert_eq!(ended, Err(SignInError::TimedOut));
    assert_eq!(opened.lock().unwrap().len(), 1);
    assert!(started.elapsed() >= WAIT, "{:?}", started.elapsed());
}

#[tokio::test]
async fn cancelling_ends_the_wait_and_frees_the_listener() {
    let (_dir, store) = seed::open_paused().await;
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Google, 9)]);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let browse = browser(opened.clone(), None);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    // The person presses Cancel a minute into the wait.
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        drop(stop);
    });
    let started = tokio::time::Instant::now();
    let ended = sign_in_with(
        OAuthIssuer::Google,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &mail_auth::Vault::in_memory(),
            saved: &saved,
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        async move {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the signal ends either way, the sign-in being over"
            )]
            let _ = stopped.await;
        },
    )
    .await;
    assert_eq!(ended, Err(SignInError::Cancelled));
    assert!(started.elapsed() < WAIT, "{:?}", started.elapsed());
    // The browser coming back now finds nobody listening.
    let page = opened.lock().unwrap()[0].clone();
    let port = url::Url::parse(&param(&page, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
}

#[tokio::test]
async fn letting_go_of_a_clients_sign_in_frees_the_listener() {
    let (_dir, store) = seed::open().await;
    let client = mail_core::client::Client::open(
        Arc::new(store),
        mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
    );
    client.reach(mail_core::client::Reach::new(|store| {
        mail_core::Mail::new(store, tokio::runtime::Handle::current())
            .with_vault(mail_auth::Vault::in_memory())
            .with_clients(mail_auth::clients::registry_of(vec![self::client(
                OAuthIssuer::Google,
                9,
            )]))
    }));
    let (said, mut page) = tokio::sync::mpsc::unbounded_channel();
    let net = client.net();
    let signing = net.sign_in(
        OAuthIssuer::Google,
        Mode::Add,
        mail_core::client::SignIn {
            kept: Arc::new(|_| {}),
            browse: Arc::new(move |url: &str| {
                said.send(url.to_owned()).map_err(std::io::Error::other)
            }),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
    );
    let page = tokio::select! {
        ended = signing => panic!("nobody came back, and it ended: {ended:?}"),
        page = page.recv() => page.unwrap(),
    };
    // The future is gone; the task it left lets the port go when it next runs.
    let port = url::Url::parse(&param(&page, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("still listening for the browser");
}

#[tokio::test]
async fn signing_in_again_as_someone_else_keeps_nothing() {
    let (port, _) = issuer("someone-else@example.test").await;
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Google, port)]);
    // The account being signed in again, added the ordinary way first.
    let browse = browser(Arc::default(), Some("/?code=c&state={state}"));
    let (first_port, _) = issuer("you@example.test").await;
    let first = sign_in_with(
        OAuthIssuer::Google,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &secrets,
            saved: &mail_auth::clients::registry_of(vec![client(OAuthIssuer::Google, first_port)]),
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await
    .expect("the account is added");

    let again = sign_in_with(
        OAuthIssuer::Google,
        Mode::Again {
            address: "You@example.test".to_owned(),
        },
        Direct {
            store: &store,
            secrets: &secrets,
            saved: &saved,
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await;
    assert_eq!(
        again,
        Err(SignInError::OtherAccount {
            asked: "you@example.test".to_owned(),
            signed: "someone-else@example.test".to_owned(),
        })
    );
    assert_eq!(accounts_of(&store).await.len(), 1);
    assert!(signed_in(&secrets, first.account).await);
}

/// A work account here under its login name is signed in again as itself, though its provider
/// answers with its mail address first. It is read over IMAP here, so adding it once more, which
/// asks for Graph, ends with the permissions its own plan needs and never a Graph token for IMAP.
#[tokio::test]
async fn an_account_here_under_its_login_name_is_signed_in_again_as_itself() {
    let login = "ada@contoso.onmicrosoft.com";
    let (port, _) = issuer("ada.l@contoso.com ada@contoso.onmicrosoft.com").await;
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Microsoft, port)]);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let browse = browser(opened.clone(), Some("/?code=c&state={state}"));
    let environment = Environment::default();
    let now = jiff::Timestamp::now();
    let added = mail_core::account::add_receiving(
        &store,
        mail_core::account::Requested {
            address: login,
            manual: None,
            microsoft: true,
            graph: false,
            receive: mail_core::account::Receive::Imap,
        },
        now,
        mail_core::account::Credentials {
            password: None,
            saved: &saved,
            secrets: &secrets,
            environment: &environment,
            on_url: &|url| browse(url).expect("the browser opens"),
            signed: None,
        },
    )
    .await
    .expect("its login name is its own");
    // Asked for by its address, or added once more from the menu, which names none.
    let named = Mode::Again {
        address: login.to_owned(),
    };
    for mode in [named, Mode::Add] {
        let again = sign_in_with(
            OAuthIssuer::Microsoft,
            mode,
            Direct {
                store: &store,
                secrets: &secrets,
                saved: &saved,
                environment: &environment,
                browse: &browse,
                providers: &Providers::default(),
                wait: WAIT,
                now,
            },
            never(),
        )
        .await
        .expect("it is signed in again");
        assert_eq!((&again.account, again.updated), (&added.account, true));
        assert_eq!(accounts_of(&store).await.len(), 1);
        let last = param(opened.lock().unwrap().last().unwrap(), "scope");
        assert!(last.contains("IMAP.AccessAsUser.All"), "{last}");
    }
    // Added, signed in again by name, then asked for Graph and asked again for its own.
    assert_eq!(opened.lock().unwrap().len(), 4);
}

/// Whether `account` has a browser sign-in kept.
async fn signed_in(secrets: &mail_auth::Vault, account: AccountId) -> bool {
    matches!(
        secrets
            .get(&mail_auth::Entry::new(
                &account,
                mail_auth::Slot::IncomingPassword
            ))
            .await,
        Ok(Credential::OAuth { .. })
    )
}

/// A provider a person added, that signs in in the browser.
const HOME: &str = r#"
        [[provider]]
        id = "home"
        name = "Home Server"
        addresses = ["home.example"]
        imap = { host = "imap.home.example", port = 993, tls = "implicit" }
        smtp = { host = "smtp.home.example", port = 465, tls = "implicit" }
        [provider.oauth]
        authorize = "https://login.home.example/authorize"
        token = "https://login.home.example/token"
        userinfo = "https://login.home.example/userinfo"
        scopes = ["mail", "email"]
        parameters = [["prompt", "consent"]]
        client_id = "mailo-at-home"
    "#;

/// A provider a person added that says its person is someone at Gmail is not believed: the Gmail
/// account already here is left as it was, and none is added.
#[tokio::test]
async fn an_added_provider_cannot_sign_in_as_an_address_that_is_not_its_own() {
    let providers = Providers::with(HOME).unwrap();
    let added = mail_auth::clients::added(&providers).remove(0);
    let home = added.issuer.clone();
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let environment = Environment::default();
    let browse = browser(Arc::default(), Some("/?code=c&state={state}"));
    let mut ends = Vec::new();
    for (issuer_named, whose) in [
        (OAuthIssuer::Google, "you@gmail.com"),
        (home.clone(), "you@gmail.com"),
        (home, "new@gmail.com"),
    ] {
        let (port, _) = issuer(whose).await;
        let google = client(OAuthIssuer::Google, port);
        let here = match &issuer_named {
            OAuthIssuer::Google => google,
            _ => OAuthClient {
                issuer: issuer_named.clone(),
                client_id: added.client_id.clone(),
                ..google
            },
        };
        let saved = mail_auth::clients::registry_of(vec![here]);
        let direct = Direct {
            store: &store,
            secrets: &secrets,
            saved: &saved,
            environment: &environment,
            browse: &browse,
            providers: &providers,
            wait: WAIT,
            now: jiff::Timestamp::now(),
        };
        ends.push(sign_in_with(issuer_named, Mode::Add, direct, never()).await);
    }
    let gmail = ends[0]
        .as_ref()
        .expect("the Gmail account is added")
        .account
        .clone();
    for (end, signed) in ends[1..].iter().zip(["you@gmail.com", "new@gmail.com"]) {
        assert_eq!(
            end,
            &Err(SignInError::NotItsAddress {
                signed: signed.to_owned(),
                provider: "Home Server".to_owned(),
            })
        );
    }
    let [kept] = &accounts_of(&store).await[..] else {
        panic!("only the Gmail account");
    };
    assert_eq!(kept.id, gmail);
    assert!(matches!(
        &kept.plan.auth,
        AuthPlan::OAuth {
            issuer: OAuthIssuer::Google,
            ..
        }
    ));
}

/// A provider a person added signs in at its own page, as the client its row names; and with the
/// row gone signing in again says its sign-in is not set up.
#[tokio::test]
async fn an_added_provider_signs_in_and_not_again_once_its_row_is_gone() {
    let providers = Providers::with(HOME).unwrap();
    let [added] = &mail_auth::clients::added(&providers)[..] else {
        panic!("one client");
    };
    assert_eq!(
        added.endpoints.token.as_str(),
        "https://login.home.example/token"
    );
    let home = added.issuer.clone();

    let (port, asked) = issuer("me@home.example").await;
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let here = OAuthClient {
        endpoints: mail_auth::oauth::Endpoints::parse(
            &format!("http://127.0.0.1:{port}/authorize"),
            &format!("http://127.0.0.1:{port}/token"),
        )
        .unwrap(),
        whose: Whose::Userinfo(format!("http://127.0.0.1:{port}/userinfo")),
        ..added.clone()
    };
    let saved = mail_auth::clients::registry_of(vec![here]);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let browse = browser(opened.clone(), Some("/?code=the-code&state={state}"));
    // One typed for Google or Microsoft is never sent to a server of the person's own.
    let environment = Environment {
        oauth_client_id: Some("typed-for-google".to_owned()),
        ..Environment::default()
    };
    let direct = |providers| Direct {
        store: &store,
        secrets: &secrets,
        saved: &saved,
        environment: &environment,
        browse: &browse,
        providers,
        wait: WAIT,
        now: jiff::Timestamp::now(),
    };
    let account = sign_in_with(home.clone(), Mode::Add, direct(&providers), never())
        .await
        .expect("the account is added");
    assert_eq!(account.address, "me@home.example");
    let page = opened.lock().unwrap()[0].clone();
    assert_eq!(param(&page, "client_id"), "mailo-at-home");
    assert_eq!(param(&page, "scope"), "mail email");
    assert_eq!(param(&page, "prompt"), "consent");
    assert_eq!(asked.lock().unwrap().len(), 2);

    let [stored] = &accounts_of(&store).await[..] else {
        panic!("one account");
    };
    assert!(matches!(&stored.plan.auth, AuthPlan::OAuth { issuer, .. } if *issuer == home));
    let again = Mode::Again {
        address: "me@home.example".to_owned(),
    };
    let gone = sign_in_with(home.clone(), again, direct(&Providers::default()), never()).await;
    assert_eq!(gone.unwrap_err(), SignInError::NoClient(home));
    assert_eq!(opened.lock().unwrap().len(), 1, "no page is opened");
}

/// Adding an address that was typed, as the form and the command line do: a browser signed in as
/// someone else gives nothing to keep under it.
#[tokio::test]
async fn a_typed_address_is_not_signed_in_as_someone_else() {
    for (named, whose, ends_well) in [
        (OAuthIssuer::Google, "Ada@example.test", true),
        (OAuthIssuer::Google, "someone-else@example.test", false),
        (OAuthIssuer::Microsoft, "someone-else@example.test", false),
    ] {
        let (port, _) = issuer(whose).await;
        let opened = Arc::new(Mutex::new(Vec::new()));
        let browse = browser(opened.clone(), Some("/?code=c&state={state}"));
        let signed = mail_core::account::authorize(
            &client(named.clone(), port),
            &["mail".to_owned()],
            "ada@example.test",
            &|url| browse(url).expect("the browser opens"),
            jiff::Timestamp::now(),
        )
        .await;
        match signed {
            Ok(Credential::OAuth { .. }) => assert!(ends_well, "{named:?} {whose}"),
            Ok(other) => panic!("{other:?}"),
            Err(why) => {
                assert!(!ends_well, "{named:?} {whose}: {why}");
                assert_eq!(
                    why.to_string(),
                    "You signed in as someone-else@example.test, not ada@example.test. \
                     If both are yours, use someone-else@example.test."
                );
            }
        }
        let page = opened.lock().unwrap()[0].clone();
        assert_ne!(param(&page, "scope"), "mail", "it asks who signed in");
        assert_eq!(param(&page, "login_hint"), "ada@example.test");
    }
}

/// A sign-in that is refused leaves nothing: no account at a new address, and an account on IMAP
/// still on IMAP.
#[tokio::test]
async fn a_refused_sign_in_changes_no_account() {
    let (port, _) = issuer("someone-else@example.test").await;
    let saved = mail_auth::clients::registry_of(vec![
        client(OAuthIssuer::Google, port),
        client(OAuthIssuer::Microsoft, port),
    ]);
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let environment = Environment::default();
    let browse = browser(Arc::default(), Some("/?code=c&state={state}"));
    let on_url = |url: &str| browse(url).expect("the browser opens");
    let credentials = |saved| mail_core::account::Credentials {
        password: None,
        saved,
        secrets: &secrets,
        environment: &environment,
        on_url: &on_url,
        signed: None,
    };
    let requested = |address, microsoft| mail_core::account::Requested {
        address,
        manual: None,
        microsoft,
        graph: false,
        receive: match microsoft {
            true => mail_core::account::Receive::Imap,
            false => mail_core::account::Receive::Usual,
        },
    };
    let now = jiff::Timestamp::now();
    let add = mail_core::account::add_receiving;
    add(
        &store,
        requested("ada@gmail.com", false),
        now,
        credentials(&saved),
    )
    .await
    .expect_err("someone else signed in");
    assert!(accounts_of(&store).await.is_empty());

    // No client yet, so it is added without a sign-in.
    let none = ClientRegistry::default();
    let work = "ada@contoso.onmicrosoft.com";
    let added = add(&store, requested(work, true), now, credentials(&none))
        .await
        .unwrap();
    let before = accounts_of(&store).await;
    mail_core::account::switch_to_graph(&store, added.account, now, credentials(&saved))
        .await
        .expect_err("someone else signed in");
    assert_eq!(accounts_of(&store).await, before);
}

/// Turning contacts on asks for one more permission. Saying no to it, on the page or by leaving
/// contacts unticked, leaves the sign-in mail uses exactly as it was and contacts off.
#[tokio::test]
async fn declining_the_contacts_permission_leaves_mail_as_it_was() {
    let (port, _) = issuer("you@example.test").await;
    let (_dir, store) = seed::open().await;
    let store = Arc::new(store);
    let secrets = mail_auth::Vault::in_memory();
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Google, port)]);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let browse = browser(opened.clone(), Some("/?code=the-code&state={state}"));
    sign_in_with(
        OAuthIssuer::Google,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &secrets,
            saved: &saved,
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await
    .expect("the account is added");
    let account = accounts_of(&store).await.remove(0).id;
    let key = mail_auth::Entry::new(&account, mail_auth::Slot::IncomingPassword);
    let kept = |credential: Credential| match credential {
        Credential::OAuth { refresh, .. } => refresh.expose().to_owned(),
        other => panic!("{other:?}"),
    };
    assert_eq!(kept(secrets.get(&key).await.unwrap()), "r1");
    let mail = mail_core::Mail::new(store.clone(), tokio::runtime::Handle::current())
        .with_vault(secrets.clone())
        .with_clients(saved);

    let denied = browser(opened.clone(), Some("/?error=access_denied&state={state}"));
    let said = mail
        .contacts()
        .turn_on(&account, Ask::IfMissing, &denied, WAIT)
        .await;
    assert_eq!(said, Err(ConsentError::Declined));
    let asked = opened.lock().unwrap().last().unwrap().clone();
    assert!(
        param(&asked, "scope").contains("https://www.googleapis.com/auth/carddav"),
        "{asked}"
    );

    let (port, _) = issuer_granting(
        "you@example.test",
        r#"{"access_token":"a2","refresh_token":"r2","token_type":"Bearer","expires_in":1800,
            "scope":"https://mail.google.com/"}"#,
    )
    .await;
    let mail = mail.with_clients(mail_auth::clients::registry_of(vec![client(
        OAuthIssuer::Google,
        port,
    )]));
    let ticked_off = browser(opened.clone(), Some("/?code=the-code&state={state}"));
    let said = mail
        .contacts()
        .turn_on(&account, Ask::IfMissing, &ticked_off, WAIT)
        .await;
    assert_eq!(said, Err(ConsentError::NoContacts));

    assert_eq!(kept(secrets.get(&key).await.unwrap()), "r1");
    let sources = in_read!(store, |read| mail_store::contact::sources(&mut read)
        .await
        .unwrap());
    assert!(sources.is_empty(), "{sources:?}");
}

/// A tenant or a registration that will not allow the sign-in answers `access_denied` too, and
/// says why: that is not the person cancelling, and its words are what they are told.
#[tokio::test]
async fn a_refusal_the_issuer_explains_is_told_in_its_words() {
    let (port, _) = issuer("you@example.test").await;
    let (_dir, store) = seed::open().await;
    let secrets = mail_auth::Vault::in_memory();
    let saved = mail_auth::clients::registry_of(vec![client(OAuthIssuer::Google, port)]);
    let browse = browser(
        Arc::default(),
        Some("/?error=access_denied&error_description=Not+for+this+organisation&state={state}"),
    );
    let ended = sign_in_with(
        OAuthIssuer::Google,
        Mode::Add,
        Direct {
            store: &store,
            secrets: &secrets,
            saved: &saved,
            environment: &Environment::default(),
            browse: &browse,
            providers: &Providers::default(),
            wait: WAIT,
            now: jiff::Timestamp::now(),
        },
        never(),
    )
    .await;
    assert_eq!(
        ended.unwrap_err().to_string(),
        "Couldn't sign in: Not for this organisation"
    );
    assert!(accounts_of(&store).await.is_empty());
}
