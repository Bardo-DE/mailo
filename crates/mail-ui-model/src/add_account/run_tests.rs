//! The whole sheet over fakes that count: look only when asked, add only once, a password to the
//! add and nowhere else, a browser sign-in ended by dropping it. The last test is the real add.

use super::*;
use crate::add_account::flow::{Do, Flow, Step};
use mail_core::client::SecretText;
use mail_core::client::discover::{Gap, Source};
use mail_domain::presets::Manual;
use mail_domain::{Endpoint, Tls};
use mail_logic::password::Password;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

const PASSWORD: &str = "s3cret-pass-4417";
const AUTHORIZE: &str = "https://accounts.example.test/o/oauth2/auth?client_id=abc&state=xyz";

/// What the fakes were asked.
#[derive(Default)]
struct Log {
    lookups: Mutex<Vec<String>>,
    jmaps: Mutex<Vec<String>>,
    adds: Mutex<Vec<(String, Option<String>, bool)>>,
    setups: Mutex<Vec<Setup>>,
}

/// How each seam answers.
#[derive(Clone)]
struct Script {
    lookup: Result<(), Failed>,
    jmap: Result<String, String>,
    add: Result<Mail, Failure>,
    client: bool,
    /// A browser sign-in finishes when this is notified; `None` refuses it.
    release: Arc<Notify>,
    signed_in: Result<(), String>,
}

impl Default for Script {
    fn default() -> Self {
        Script {
            lookup: Ok(()),
            jmap: Err("no jmap".to_owned()),
            add: Ok(Mail::Working),
            client: true,
            release: Arc::new(Notify::new()),
            signed_in: Ok(()),
        }
    }
}

fn imap_found(address: &str) -> Found {
    let manual = Manual {
        imap: mail_domain::Endpoint {
            host: "imap.example.test".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.example.test".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    Found {
        source: Source::Autoconfig,
        preset: presets::manual(address, &manual, jiff::Timestamp::now()),
    }
}

/// Seams that reach nothing, answering as `script` says and counting in `log`.
fn seams(script: &Script, log: &Arc<Log>) -> Seams {
    let (s, l) = (script.clone(), log.clone());
    let lookup = move |address: String| -> Waiting<Result<Found, Failed>> {
        l.lookups.lock().unwrap().push(address.clone());
        let found = s.lookup.clone().map(|()| imap_found(&address));
        Box::pin(async move { found })
    };
    let (s, l) = (script.clone(), log.clone());
    let jmap = move |url: String| -> Waiting<Result<String, String>> {
        l.jmaps.lock().unwrap().push(url);
        let found = s.jmap.clone();
        Box::pin(async move { found })
    };
    let client = script.client;
    let s = script.clone();
    let l = log.clone();
    let add = move |request: Request| -> Waiting<Result<Mail, Failure>> {
        let Request {
            address,
            password,
            signed,
            setup,
        } = request;
        l.setups.lock().unwrap().push(setup);
        l.adds.lock().unwrap().push((
            address,
            password.map(|password| password.expose().to_owned()),
            signed.is_some(),
        ));
        let added = s.add.clone();
        Box::pin(async move { added })
    };
    let s = script.clone();
    Seams {
        providers: Arc::default(),
        lookup: Arc::new(lookup),
        jmap: Arc::new(jmap),
        client: Arc::new(move |_| client),
        authorize: Arc::new(move |_, urls| {
            let s = s.clone();
            Box::pin(async move {
                urls(AUTHORIZE);
                s.release.notified().await;
                s.signed_in
                    .clone()
                    .map(|()| Credential::Password(SecretText::new("refresh-token")))
            })
        }),
        add: Arc::new(add),
    }
}

fn into(tell: &mpsc::UnboundedSender<Event>) -> impl Fn(Event) + Clone + Send + Sync + 'static {
    let tell = tell.clone();
    move |event| tell.send(event).expect("the test listens")
}

/// The sheet and everything it starts, until it closes or waits for the person.
struct Sheet {
    flow: Flow,
    seams: Seams,
    log: Arc<Log>,
    opened: Vec<String>,
    /// How it closed: the address added, if one was.
    closed: Option<Option<String>>,
    /// The address kept though its mail was refused.
    kept: Option<String>,
}

impl Sheet {
    fn new(script: &Script) -> Sheet {
        let log = Arc::new(Log::default());
        Sheet {
            flow: Flow::new(Arc::default(), None),
            seams: seams(script, &log),
            log,
            opened: Vec::new(),
            closed: None,
            kept: None,
        }
    }

    /// Hand the sheet `events`, and what comes of each, until nothing is left running.
    async fn does(&mut self, events: impl IntoIterator<Item = Event>) {
        for event in events {
            let (tell, mut told) = mpsc::unbounded_channel();
            let mut next = Some(event);
            while let Some(event) = next {
                let flow = std::mem::take(&mut self.flow);
                let (flow, todo) = flow.update(event, jiff::Timestamp::now());
                self.flow = flow;
                match todo {
                    Some(Do::Start(job)) => {
                        tokio::spawn(run(job, self.seams.clone(), into(&tell)));
                    }
                    Some(Do::OpenPage(url)) => self.opened.push(url),
                    Some(Do::Close(added)) => self.closed = Some(added),
                    Some(Do::Keep(address)) => self.kept = Some(address),
                    None => {}
                }
                next = match self.flow.waits() {
                    true => tokio::time::timeout(Duration::from_secs(20), told.recv())
                        .await
                        .expect("the sheet waits for something that never comes"),
                    false => None,
                };
            }
        }
    }

    /// Pick `id` and send its form.
    async fn signs_in(&mut self, id: &str, address: &str, password: Option<&str>) {
        let typed = password.map(|text| Event::Password(Password::new(text.to_owned())));
        let events = [
            Event::Pick(mail_domain::providers::by_id(id).unwrap().id.clone()),
            Event::Address(address.to_owned()),
        ]
        .into_iter()
        .chain(typed)
        .chain([Event::Submit]);
        self.does(events).await;
    }

    fn failure(&self) -> Failure {
        match &self.flow.step {
            Step::Failed { failure, .. } => failure.clone(),
            step => panic!("{step:?}"),
        }
    }
}

#[tokio::test]
async fn a_password_account_is_looked_up_once_and_added_with_its_password() {
    for (id, address) in [
        ("generic-imap", "Ada@Example.test"),
        ("icloud", "ada@icloud.com"),
    ] {
        let mut sheet = Sheet::new(&Script::default());
        sheet.signs_in(id, address, Some(PASSWORD)).await;
        let address = address.to_lowercase();
        assert_eq!(sheet.closed, Some(Some(address.clone())));
        assert_eq!(
            *sheet.log.adds.lock().unwrap(),
            [(address, Some(PASSWORD.to_owned()), false)]
        );
        assert_eq!(sheet.log.lookups.lock().unwrap().len(), 1, "{id}");
    }
}

#[tokio::test]
async fn a_browser_account_opens_its_page_and_is_added_with_the_credential() {
    let script = Script::default();
    script.release.notify_one();
    let mut sheet = Sheet::new(&script);
    sheet.signs_in("google", "ada@gmail.com", None).await;
    assert_eq!(sheet.opened, [AUTHORIZE]);
    assert!(sheet.log.lookups.lock().unwrap().is_empty());
    assert_eq!(
        *sheet.log.adds.lock().unwrap(),
        [("ada@gmail.com".to_owned(), None, true)]
    );
    assert_eq!(sheet.closed, Some(Some("ada@gmail.com".to_owned())));
}

#[tokio::test]
async fn a_browser_sign_in_with_no_client_opens_nothing_and_a_refused_one_says_why() {
    let mut sheet = Sheet::new(&Script {
        client: false,
        ..Script::default()
    });
    sheet.signs_in("google", "ada@gmail.com", None).await;
    assert_eq!(sheet.failure(), Fault::NoClient.into());
    assert!(sheet.opened.is_empty());

    let script = Script {
        signed_in: Err("declined".to_owned()),
        ..Script::default()
    };
    script.release.notify_one();
    let mut sheet = Sheet::new(&script);
    sheet.signs_in("google", "ada@gmail.com", None).await;
    assert_eq!(
        sheet.failure(),
        Failure {
            fault: Fault::Refused,
            detail: Some("declined".to_owned()),
        }
    );
    assert!(sheet.log.adds.lock().unwrap().is_empty());
}

/// Dropping a sign-in that waits for the browser drops the seam's future, and with it whatever
/// it listens on.
#[tokio::test]
async fn dropping_a_browser_sign_in_ends_it() {
    let held = Arc::new(());
    let kept = held.clone();
    let mut seams = seams(&Script::default(), &Arc::default());
    seams.authorize = Arc::new(move |_, urls| {
        let listener = kept.clone();
        Box::pin(async move {
            urls(AUTHORIZE);
            let _listener = listener;
            std::future::pending().await
        })
    });
    let (tell, mut told) = mpsc::unbounded_channel();
    let job = Job::Browser(SignIn {
        address: "ada@gmail.com".to_owned(),
        issuer: OAuthIssuer::Google,
        setup: Box::new(Setup::Discovered(Box::new(mail_domain::presets::gmail(
            "ada@gmail.com",
            jiff::Timestamp::now(),
        )))),
    });
    let task = tokio::spawn(run(job, seams, into(&tell)));
    assert!(matches!(told.recv().await, Some(Event::Page(url)) if url == AUTHORIZE));
    assert_eq!(Arc::strong_count(&held), 3);
    drop(tell);
    task.abort();
    assert!(told.recv().await.is_none(), "it went on");
    assert_eq!(Arc::strong_count(&held), 1);
}

#[tokio::test]
async fn each_way_a_lookup_fails_is_its_own_fault_and_no_servers_asks_for_them() {
    let nothing = |gap| Failed::NoServers {
        address: "ada@example.test".to_owned(),
        gap,
        tried: String::new(),
    };
    for (failed, fault) in [
        (nothing(Gap::PersonalMicrosoft), Some(Fault::Forbidden)),
        (
            Failed::Unreachable {
                address: "ada@example.test".to_owned(),
                retry: mail_domain::Retry::Now,
                why: "offline".to_owned(),
            },
            Some(Fault::Unreachable),
        ),
        (
            Failed::Broken("no runtime".to_owned()),
            Some(Fault::Unreachable),
        ),
        (nothing(Gap::Nothing), None),
        (nothing(Gap::StartTlsOnly), None),
    ] {
        let mut sheet = Sheet::new(&Script {
            lookup: Err(failed),
            ..Script::default()
        });
        sheet
            .signs_in("generic-imap", "ada@example.test", Some(PASSWORD))
            .await;
        match fault {
            Some(fault) => assert_eq!(sheet.failure(), fault.into()),
            None => assert!(matches!(sheet.flow.step, Step::Servers { .. })),
        }
    }

    let mut sheet = Sheet::new(&Script::default());
    sheet
        .signs_in("generic-imap", "not an address", Some(PASSWORD))
        .await;
    // Not looked up at all: the form stays, saying why.
    let said = crate::copy::errors::not_an_address("not an address");
    assert!(
        matches!(&sheet.flow.step, Step::SignIn { refused: Some(why), .. } if *why == said),
        "{:?}",
        sheet.flow.step
    );
    assert!(sheet.log.lookups.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_add_says_the_servers_words_and_adds_nothing() {
    for fault in [Fault::Refused, Fault::Unreachable, Fault::Unsaved] {
        let failure = Failure {
            fault,
            detail: Some("-ERR [AUTH] no".to_owned()),
        };
        let mut sheet = Sheet::new(&Script {
            add: Err(failure.clone()),
            ..Script::default()
        });
        sheet
            .signs_in("generic-imap", "ada@example.test", Some(PASSWORD))
            .await;
        assert_eq!(sheet.failure(), failure);
        assert_eq!(sheet.closed, None);
    }
}

#[tokio::test]
async fn jmap_found_alone_is_added_with_its_session_and_the_autoconfig_wins_when_both_answer() {
    const SESSION: &str = "https://jmap.example.test/session";
    let jmap = Setup::Jmap {
        session: Some(SESSION.to_owned()),
        login: None,
        auth: HttpAuth::Basic,
    };
    for (lookup, alone) in [(Err(Failed::Broken("x".to_owned())), true), (Ok(()), false)] {
        let mut sheet = Sheet::new(&Script {
            lookup,
            jmap: Ok(SESSION.to_owned()),
            ..Script::default()
        });
        sheet
            .signs_in("generic-imap", "ada@example.test", Some(PASSWORD))
            .await;
        let setups = sheet.log.setups.lock().unwrap();
        assert_eq!(setups.len(), 1);
        assert_eq!(setups[0] == jmap, alone);
        assert_eq!(
            *sheet.log.jmaps.lock().unwrap(),
            ["https://example.test/.well-known/jmap"]
        );
    }
}

/// The real add, against a server nobody listens on: the check after it fails, and an account
/// that was new is not kept, nor its password. One that was already here stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_account_whose_first_sign_in_fails_is_not_kept_and_an_old_one_is() {
    use mail_core::client::testing::{Store, core::mail::Mail};
    use mail_core::client::{ClientConfig, Reach, Vault};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("mail.db")).await.unwrap();
    let runtime = tokio::runtime::Handle::current();
    let client = Client::open(Arc::new(store), ClientConfig::new(runtime.clone()));
    let vault = Vault::in_memory();
    client.reach(Reach::new(move |store| {
        Mail::new(store, runtime.clone()).with_vault(vault.clone())
    }));
    // A port that was just given back: nothing answers on it.
    let port = {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        held.local_addr().unwrap().port()
    };
    let server = Endpoint {
        host: "127.0.0.1".to_owned(),
        port,
        tls: Tls::Implicit,
    };
    let setup = Setup::Imap(Manual {
        imap: server.clone(),
        smtp: server,
        login: None,
    });
    let address = "ada@example.test";
    let add = {
        let (client, setup) = (client.clone(), setup.clone());
        move || {
            (Seams::real(client.clone()).add)(Request {
                address: address.to_owned(),
                setup: setup.clone(),
                password: Some(Password::new(PASSWORD.to_owned())),
                signed: None,
            })
        }
    };

    let refused = add().await;
    assert_eq!(refused.unwrap_err().fault, Fault::Unreachable);
    assert!(
        client.query().known_accounts().await.is_empty(),
        "it was kept"
    );

    // Added with no password yet, so there is nothing to try.
    client
        .net()
        .add_with_password(
            address,
            Some(&setup),
            false,
            false,
            jiff::Timestamp::now(),
            mail_core::client::Proof {
                password: None,
                on_url: Arc::new(|_: &str| {}),
                signed: None,
            },
        )
        .await
        .unwrap();
    let before = client.query().known_accounts().await;
    assert_eq!(before.len(), 1);
    let again = add().await;
    assert_eq!(again.unwrap_err().fault, Fault::Unreachable);
    assert_eq!(
        client.query().known_accounts().await,
        before,
        "it was removed"
    );
}

/// Servers that only an SRV record named, outside the address's domain: the sheet waits, and the
/// password goes nowhere.
#[tokio::test]
async fn servers_only_dns_named_elsewhere_are_not_sent_a_password_unasked() {
    let mut sheet = Sheet::new(&Script::default());
    sheet.seams.lookup = Arc::new(|address: String| -> Waiting<Result<Found, Failed>> {
        Box::pin(async move {
            Ok(Found {
                source: Source::Srv,
                ..imap_found(&address)
            })
        })
    });
    sheet
        .signs_in("generic-imap", "ada@firm.example", Some(PASSWORD))
        .await;
    assert!(
        matches!(sheet.flow.step, Step::Servers { .. }),
        "{:?}",
        sheet.flow.step
    );
    assert!(sheet.log.adds.lock().unwrap().is_empty());
}
