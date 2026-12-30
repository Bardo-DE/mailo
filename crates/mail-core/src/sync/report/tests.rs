use super::*;
use crate::support_tests::{account, caps, now, with_password};
use crate::sync::error::PassError;
use mail_domain::*;
use mail_net::NetError;
use mail_store::Store;
use std::sync::Arc;

/// A store with one IMAP account at `port` over plaintext, with capabilities fresh enough that a
/// pass does not ask the server for them.
async fn store_at(port: u16) -> (tempfile::TempDir, Arc<Store>) {
    let (dir, store) = mail_store::testing::open().await;
    let store = Arc::new(store);
    let plan = AccountPlan {
        address: "ada@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "127.0.0.1".to_owned(),
            port,
            tls: Tls::Plaintext,
        }),
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 1,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    let mut write = store.write().await.unwrap();
    mail_store::account::put(
        &mut write,
        &mail_store::account::NewAccount {
            id: &account(),
            plan: &plan,
            caps: Some(&AccountCaps {
                archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
                ..caps()
            }),
            at: now(),
        },
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    (dir, store)
}

/// A handle over `store` with `secrets`, at `at`.
fn mail(store: &Arc<Store>, secrets: mail_auth::Vault, at: jiff::Timestamp) -> crate::Mail {
    crate::Mail::new(store.clone(), tokio::runtime::Handle::current())
        .with_vault(secrets)
        .with_clock(crate::mail::Clock::following(move || at))
}

#[tokio::test]
async fn a_missing_credential_fails_the_account_as_needing_a_sign_in() {
    let (_dir, store) = store_at(1).await;
    let ends = mail(&store, mail_auth::Vault::in_memory(), now())
        .sync()
        .run(Hooks::default())
        .await
        .unwrap();
    let [PassEnd::Failed { retry, error, .. }] = ends.as_slice() else {
        panic!("one failed account expected: {ends:?}");
    };
    assert_eq!(*retry, Retry::NeedsReauth);
    assert!(matches!(**error, PassError::NoCredential { .. }), "{error}");
}

#[tokio::test]
async fn an_unreachable_server_fails_the_account_with_a_wait() {
    let (_dir, store) = store_at(1).await;
    let secrets = mail_auth::Vault::in_memory();
    with_password(&secrets, "s3cr3t-pass");
    let ends = mail(&store, secrets.clone(), now())
        .sync()
        .run(Hooks::default())
        .await
        .unwrap();
    let [PassEnd::Failed { retry, pause, .. }] = ends.as_slice() else {
        panic!("one failed account expected: {ends:?}");
    };
    assert!(matches!(retry, Retry::After(_)), "{retry:?}");
    assert_eq!(
        *pause,
        Pause::Unreachable,
        "a refused connection is a server that cannot be reached"
    );
}

/// How each pass ended is kept, so a window opened later can say since when an account has not
/// been fetched: a failure is recorded without forgetting the last finish, and a finish clears it.
#[tokio::test]
async fn how_a_pass_ended_is_kept_in_the_store() {
    let (_dir, store) = store_at(1).await;
    let secrets = mail_auth::Vault::in_memory();
    with_password(&secrets, "s3cr3t-pass");
    let mut write = store.write().await.unwrap();
    mail_store::account::pass_finished(&mut write, &account(), now())
        .await
        .unwrap();
    write.commit().await.unwrap();
    let later = now() + jiff::SignedDuration::from_mins(40);
    let ends = mail(&store, secrets, later)
        .sync()
        .run(Hooks::default())
        .await
        .unwrap();
    assert!(
        matches!(ends.as_slice(), [PassEnd::Failed { .. }]),
        "{ends:?}"
    );
    let mut read = store.read().await.unwrap();
    let passes = mail_store::account::passes(&mut read, &account())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(passes.finished, Some(now()), "the last finish is kept");
    assert_eq!(passes.failed.map(|failed| failed.at), Some(later));
}

#[tokio::test]
async fn a_mailbox_that_fails_lands_in_trouble_with_its_decision() {
    // A server that accepts the connection and hangs up on everything after it: the account is
    // reachable, and every mailbox in it fails.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            drop(sock);
        }
    });
    let (_dir, store) = store_at(port).await;
    let secrets = mail_auth::Vault::in_memory();
    with_password(&secrets, "s3cr3t-pass");
    let ends = mail(&store, secrets.clone(), now())
        .sync()
        .run(Hooks::default())
        .await
        .unwrap();
    // Reachable, so the pass ran; the inbox failed in it, and said which mailbox and what to do.
    let [PassEnd::Finished(report)] = ends.as_slice() else {
        panic!("a finished pass with trouble expected: {ends:?}");
    };
    let inbox = report
        .trouble
        .iter()
        .find(|t| t.mailbox.as_deref() == Some("INBOX"))
        .unwrap_or_else(|| panic!("no trouble named the inbox: {report:?}"));
    assert_eq!(inbox.retry, Retry::Now);
    assert!(
        inbox
            .why
            .as_deref()
            .is_some_and(|w| w.starts_with("INBOX: "))
    );
    // The folder list is the account's own step, so it names no mailbox.
    assert!(report.trouble.iter().any(|t| t.mailbox.is_none()));
}

#[test]
fn the_trouble_a_pass_gathers_keeps_its_mailbox_and_decision() {
    let mut done = Done::default();
    done.trouble(
        Some("Archive"),
        Retry::After(std::time::Duration::from_secs(9)),
        "Archive: slow down".to_owned(),
    );
    done.trouble(None, Retry::NeedsReauth, "rules: refused".to_owned());
    assert_eq!(
        done.trouble,
        vec![
            Trouble {
                mailbox: Some("Archive".to_owned()),
                retry: Retry::After(std::time::Duration::from_secs(9)),
                why: Some("Archive: slow down".to_owned()),
            },
            Trouble {
                mailbox: None,
                retry: Retry::NeedsReauth,
                why: Some("rules: refused".to_owned()),
            },
        ]
    );
    assert!(needs_person(&done.trouble));
    assert_eq!(hold(&done.trouble), Some(std::time::Duration::from_secs(9)));
}

#[test]
fn each_failure_says_what_kind_of_wait_it_asks_for() {
    use mail_proto::Refusal;
    use std::time::Duration;
    let proto = |e: ProtoError| RuntimeError::Proto(e);
    let cases: Vec<(&str, RuntimeError, Pause)> = vec![
        (
            "refused connection",
            RuntimeError::Net(NetError::connect(
                "refused",
                std::io::Error::other("refused"),
            )),
            Pause::Unreachable,
        ),
        (
            "dropped socket",
            RuntimeError::Net(NetError::Io(std::io::Error::other("reset"))),
            Pause::Unreachable,
        ),
        (
            "hang-up mid-command",
            proto(ProtoError::UnexpectedEof),
            Pause::Unreachable,
        ),
        (
            "a connection gone silent",
            RuntimeError::Net(NetError::Stalled {
                doing: "waiting for its answer",
                after: Duration::from_secs(240),
            }),
            Pause::Unreachable,
        ),
        (
            "rate limit, with a named wait",
            proto(ProtoError::Throttled {
                reason: "slow down".into(),
                retry_after: Some(Duration::from_secs(90)),
            }),
            Pause::Throttled,
        ),
        (
            "rate limit, with none",
            proto(ProtoError::Throttled {
                reason: "slow down".into(),
                retry_after: None,
            }),
            Pause::Throttled,
        ),
        (
            "a locked keyring, which is no server's doing",
            RuntimeError::Credential(mail_auth::CredentialError::Vault(
                mail_auth::VaultError::Locked,
            )),
            Pause::Keyring,
        ),
        (
            "greylisting",
            proto(ProtoError::Refused {
                kind: Refusal::Transient,
                text: "try later".into(),
            }),
            Pause::ServerBusy {
                said: Some("try later".into()),
            },
        ),
        (
            "unreadable answer",
            proto(ProtoError::Malformed("x".into())),
            Pause::ServerBusy { said: None },
        ),
    ];
    for (name, error, expected) in cases {
        assert_eq!(error.pause(), expected, "{name}");
        // And it travels with the decision, through the constructor a pass uses.
        let retry = error.retry();
        let failure = PassFailure::of("", error);
        assert_eq!(failure.pause, expected, "{name}: PassFailure::of");
        assert_eq!(failure.retry, retry, "{name}: the decision is unchanged");
    }
}

/// A pass stopped by a silent connection leaves its account waiting to try again, on a timer,
/// never syncing for ever: the 40 hours an IDLE account sat on a socket a NAT had forgotten.
#[test]
fn a_stalled_pass_leaves_the_account_waiting_with_a_wake() {
    use crate::fetch::{Effect, Event, First, Link, Step, step};
    let error = RuntimeError::Net(NetError::Stalled {
        doing: "waiting for its answer",
        after: std::time::Duration::from_secs(240),
    });
    let failure = PassFailure::of("", error);
    let syncing = Link::Syncing {
        first: First::No,
        step: Step::Headers {
            mailbox: "INBOX".to_owned(),
        },
        count: None,
        after: Box::new(Link::Fresh),
    };
    let event = Event::Failed {
        retry: failure.retry,
        why: failure.error.to_string(),
        pause: failure.pause,
    };
    let every = std::time::Duration::from_secs(300);
    let (next, effects) = step(&syncing, event, now(), every);
    assert!(
        matches!(
            next,
            Link::Waiting {
                why: Pause::Unreachable,
                ..
            }
        ),
        "{next:?}"
    );
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::WakeAt(at) if *at > now())),
        "nothing will wake it: {effects:?}"
    );
}

/// What a pass's refusals ask of whoever runs it, read three ways today: the engine's report
/// folds each `Retry` into flags, `Done` turns the flags back into trouble, and the link reads
/// the trouble. All three must agree on who is asked and how long to wait.
#[test]
fn what_a_pass_asks_is_the_same_whichever_way_it_is_read() {
    use std::time::Duration;
    let secs = Duration::from_secs;
    type Row = (
        &'static str,
        Vec<Retry>,
        Option<Retry>,
        Option<Duration>,
        usize,
    );
    let cases: Vec<Row> = vec![
        ("nothing", vec![], None, None, 0),
        (
            "an ordinary retry and a fatal one decide nothing for the caller",
            vec![Retry::Now, Retry::Fatal],
            None,
            None,
            0,
        ),
        (
            "a refused sign-in",
            vec![Retry::NeedsReauth],
            Some(Retry::NeedsReauth),
            None,
            1,
        ),
        (
            "a grant gone",
            vec![Retry::NeedsGrant],
            Some(Retry::NeedsGrant),
            None,
            1,
        ),
        (
            "the longest wait is kept",
            vec![
                Retry::After(secs(60)),
                Retry::After(secs(3600)),
                Retry::After(secs(9)),
            ],
            None,
            Some(secs(3600)),
            1,
        ),
        (
            "a sign-in is asked before a grant, whatever the order seen",
            vec![Retry::NeedsGrant, Retry::After(secs(5)), Retry::NeedsReauth],
            Some(Retry::NeedsReauth),
            Some(secs(5)),
            3,
        ),
    ];
    for (name, seen, asked, wait, troubles) in cases {
        let mut report = SyncReport::default();
        for retry in &seen {
            report.saw(retry);
        }
        let mut done = Done::default();
        done.flags(&report);
        assert_eq!(
            person_asked(&done.trouble).map(|t| t.retry.clone()),
            asked,
            "{name}"
        );
        assert_eq!(needs_person(&done.trouble), asked.is_some(), "{name}");
        assert_eq!(hold(&done.trouble), wait, "{name}");
        assert_eq!(done.trouble.len(), troubles, "{name}");
    }
}
