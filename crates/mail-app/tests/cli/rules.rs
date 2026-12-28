//! `mailo rules`, `mailo vacation` and `mailo sieve` against a real store, and rules acting
//! inside a real sync pass against an IMAP server on a socket in this process.
//!
//! Nothing here reaches a ManageSieve server: the only accounts that would try are refused
//! before connecting, which is the behaviour under test. The push itself is tested against a
//! loopback server in `mail-core/tests/runtime/sieve.rs`.

use crate::store::acct_account;
use jiff::Timestamp;
use mail_app::cli;
use mail_core::Store;
use mail_core::fixtures::ImapEngine;
use mail_core::sync;
use mail_core::sync::report::{AccountReport, PassEnd};
use mail_domain::AccountId;
use mail_domain::*;
use mail_proto::backend::{Authenticate, ImapBackend};
use mail_proto::{ImapAuth, ImapCommand, ImapSession};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn now() -> Timestamp {
    Timestamp::from_second(1_700_000_000).unwrap()
}

async fn run(store: &Arc<Store>, words: &[&str]) -> Result<String, String> {
    let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    let command = crate::cli_mail::parse(&args)?;
    cli::run(&crate::cli_mail::mail_at(store, now()), &command).await
}

const ME: &str = "me@example.test";

/// Write an account as `account add` would, without going near a credential.
pub(crate) async fn configure(
    store: &Store,
    id: AccountId,
    plan: &AccountPlan,
    caps: &AccountCaps,
) {
    mail_core::fixtures::seed::add_planned(store, &id, plan, Some(caps)).await;
}

pub(crate) fn plan(port: u16) -> AccountPlan {
    AccountPlan {
        address: ME.to_owned(),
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
    }
}

/// A server with folders: archiving moves into `Archive`.
pub(crate) fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Supported,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        // Fresh, so a pass does not stop to re-read capabilities.
        observed_at: Timestamp::now(),
    }
}

async fn store() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    configure(&store, acct_account(), &plan(1), &caps()).await;
    mail_core::fixtures::seed::folders(&store, &acct_account(), &["INBOX"]).await;
    (Arc::new(store), dir)
}

#[tokio::test]
async fn a_rule_is_added_listed_switched_off_and_on_and_removed() {
    let (store, _dir) = store().await;
    let said = run(
        &store,
        &[
            "rules",
            "add",
            "Bills",
            "from:bank.example",
            "subject:statement",
            "--read",
            "--folder",
            "Money/Bills",
            "--stop",
        ],
    )
    .await
    .unwrap();
    assert!(
        said.contains("added rule \"Bills\" on me@example.test"),
        "{said}"
    );
    // A manual IMAP account may have ManageSieve, so the way to put it there is named.
    assert!(said.contains("mailo sieve push"), "{said}");
    run(
        &store,
        &["rules", "add", "News", "from:lists.example", "--archive"],
    )
    .await
    .unwrap();

    let listed = run(&store, &["rules"]).await.unwrap();
    assert_eq!(
        listed,
        "me@example.test:\n  \
         1. Bills: from:bank.example subject:statement → mark read, move to Money/Bills, stop\n  \
         2. News: from:lists.example → archive\n"
    );

    // The same name twice is refused, and says why.
    let again = run(&store, &["rules", "add", "News", "from:x", "--star"])
        .await
        .unwrap_err();
    assert!(again.contains("already a rule called \"News\""), "{again}");

    run(&store, &["rules", "disable", "Bills"]).await.unwrap();
    assert!(
        run(&store, &["rules", "list"])
            .await
            .unwrap()
            .contains("Bills (disabled)")
    );
    run(&store, &["rules", "enable", "Bills"]).await.unwrap();
    assert!(
        !run(&store, &["rules", "list"])
            .await
            .unwrap()
            .contains("disabled")
    );

    run(&store, &["rules", "remove", "Bills"]).await.unwrap();
    let left: Vec<String> = crate::cli_mail::client(&store)
        .stored()
        .rules(acct_account())
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(left, ["News"]);
    let missing = run(&store, &["rules", "remove", "Bills"])
        .await
        .unwrap_err();
    assert!(missing.contains("no rule \"Bills\""), "{missing}");
}

/// One message from `from`, held in the inbox with a server address, as a sync leaves it.
async fn held(store: &Store, uid: u32, from: &str) -> MessageId {
    let key = format!("{uid}@example.test");
    let raw = mail_core::fixtures::seed::put_blob(
        store,
        format!("From: {from}\r\n\r\nhi\r\n").as_bytes(),
    )
    .await;
    let message = Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&key).unwrap()),
        date: now() - jiff::SignedDuration::from_hours(24 * i64::from(uid)),
        from: Some(Address {
            name: None,
            email: from.parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: format!("message {uid}"),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&key),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some("hi".to_owned()),
            raw,
        },
        attachments: vec![],
    };
    let id = message.id;
    mail_core::write::ingest(
        store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: None,
            messages: vec![Fetched {
                remote: RemoteRef::Imap {
                    mailbox: "INBOX".to_owned(),
                    uidvalidity: 42,
                    uid,
                },
                key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&key).unwrap()),
                raw,
                message,
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn rules_run_reaches_the_mail_already_here_and_queues_what_the_user_would() {
    let (store, _dir) = store().await;
    let news = held(&store, 1, "news@lists.example").await;
    let friend = held(&store, 2, "ada@example.test").await;
    run(
        &store,
        &[
            "rules",
            "add",
            "News",
            "from:lists.example",
            "--read",
            "--archive",
        ],
    )
    .await
    .unwrap();

    let said = run(&store, &["rules", "run", "News", "--batch", "1"])
        .await
        .unwrap();
    assert!(
        said.contains("2 message(s) looked at, 1 matched, 2 change(s) queued"),
        "{said}"
    );
    let news = crate::cli_mail::client(&store)
        .stored()
        .message(news)
        .await
        .unwrap();
    assert_eq!(
        (news.mailbox, news.read),
        (MailboxRole::Archive, ReadState::Read)
    );
    let friend = crate::cli_mail::client(&store)
        .stored()
        .message(friend)
        .await
        .unwrap();
    assert_eq!(
        (friend.mailbox, friend.read),
        (MailboxRole::Inbox, ReadState::Unread)
    );
    let ops: Vec<ProtoOp> = mail_core::fixtures::seed::outbox_ops(&store, &acct_account()).await;
    let remote = RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 42,
        uid: 1,
    };
    assert_eq!(
        ops,
        vec![
            ProtoOp::SetFlags {
                remotes: vec![remote.clone()],
                read: Some(ReadState::Read),
                star: None,
            },
            ProtoOp::SetMailbox {
                remotes: vec![remote],
                role: MailboxRole::Archive,
            },
        ]
    );
}

#[tokio::test]
async fn server_side_rules_and_vacation_are_refused_where_the_provider_has_no_managesieve() {
    let dir = tempfile::tempdir().unwrap();
    let (_store_dir, store) = mail_core::fixtures::seed::open().await;
    let store = Arc::new(store);
    let gmail = presets::gmail("someone@gmail.com", now());
    configure(&store, acct_account(), &gmail.plan, &gmail.expected_caps).await;

    let body = dir.path().join("away.txt");
    std::fs::write(&body, "Back on Monday.").unwrap();
    let refused = run(
        &store,
        &[
            "vacation",
            "on",
            "--subject",
            "Away",
            "--body-file",
            body.to_str().unwrap(),
        ],
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("Google offers no ManageSieve"),
        "{refused}"
    );
    // Refused before anything was kept: a reply nobody will send is not recorded as on.
    assert_eq!(
        crate::cli_mail::client(&store)
            .stored()
            .vacation(acct_account())
            .await
            .unwrap(),
        None
    );

    for words in [&["sieve", "push"][..], &["sieve", "status"][..]] {
        let refused = run(&store, words).await.unwrap_err();
        assert!(refused.contains("rules run in this client"), "{refused}");
    }
    // Rules themselves are still kept, and said to run here.
    let said = run(
        &store,
        &["rules", "add", "News", "from:lists.example", "--archive"],
    )
    .await
    .unwrap();
    assert!(!said.contains("sieve push"), "{said}");
}

// ---------------------------------------------------------------------------------------------
// Rules inside a sync pass.
// ---------------------------------------------------------------------------------------------

/// UID, raw bytes.
pub(crate) type Maildrop = Arc<Mutex<Vec<(u32, String)>>>;
/// Every command line the server received.
pub(crate) type Heard = Arc<Mutex<Vec<String>>>;

pub(crate) fn raw(uid: u32, from: &str, subject: &str) -> String {
    format!(
        "From: {from}\r\nTo: {ME}\r\nSubject: {subject}\r\nDate: {}\r\n\
         Message-ID: <{uid}@example.test>\r\n\r\nbody of {uid}\r\n",
        jiff::fmt::rfc2822::to_string(&now().to_zoned(jiff::tz::TimeZone::UTC)).unwrap()
    )
}

/// Enough of an IMAP server for one pass: select, survey, fetch, store, move, list.
pub(crate) async fn serve(drop: Maildrop, heard: Heard) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(session(sock, drop.clone(), heard.clone()));
        }
    });
    port
}

async fn session(mut sock: tokio::net::TcpStream, drop: Maildrop, heard: Heard) {
    if sock
        .write_all(b"* OK [CAPABILITY IMAP4rev1] ready\r\n")
        .await
        .is_err()
    {
        return;
    }
    let mut buf = Vec::new();
    loop {
        let mut chunk = [0u8; 4096];
        let read = match sock.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..read]);
        while let Some(at) = buf.windows(2).position(|w| w == b"\r\n") {
            let line = String::from_utf8_lossy(&buf[..at]).to_string();
            buf.drain(..at + 2);
            heard.lock().unwrap().push(line.clone());
            let (tag, rest) = line.split_once(' ').unwrap_or(("*", ""));
            let upper = rest.to_uppercase();
            let held = drop.lock().unwrap().clone();
            let reply = if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
                let next = held.iter().map(|(uid, _)| uid + 1).max().unwrap_or(1);
                format!(
                    "* {} EXISTS\r\n* OK [UIDVALIDITY 42] ok\r\n* OK [UIDNEXT {next}] ok\r\n\
                     {tag} OK done\r\n",
                    held.len()
                )
            } else if upper.starts_with("UID FETCH") {
                let set = upper["UID FETCH ".len()..]
                    .split(' ')
                    .next()
                    .unwrap_or("")
                    .to_owned();
                let named: Vec<u32> = set.split(',').filter_map(|n| n.parse().ok()).collect();
                let mut out = String::new();
                for (seq, (uid, raw)) in held.iter().enumerate() {
                    if !set.contains(':') && !named.contains(uid) {
                        continue;
                    }
                    let item = if upper.contains("BODY.PEEK[HEADER]") {
                        let head =
                            raw.split("\r\n\r\n").next().unwrap_or("").to_owned() + "\r\n\r\n";
                        format!("FLAGS () BODY[HEADER] {{{}}}\r\n{head}", head.len())
                    } else if upper.contains("BODY.PEEK[]") {
                        format!("BODY[] {{{}}}\r\n{raw}", raw.len())
                    } else {
                        format!("FLAGS () RFC822.SIZE {}", raw.len())
                    };
                    out.push_str(&format!("* {} FETCH (UID {uid} {item})\r\n", seq + 1));
                }
                out + &format!("{tag} OK done\r\n")
            } else if upper.starts_with("UID SEARCH") {
                let uids: Vec<String> = held.iter().map(|(uid, _)| uid.to_string()).collect();
                format!("* SEARCH {}\r\n{tag} OK done\r\n", uids.join(" "))
            } else if upper.starts_with("LIST") {
                format!(
                    "* LIST () \"/\" \"INBOX\"\r\n* LIST (\\Archive) \"/\" \"Archive\"\r\n{tag} OK done\r\n"
                )
            } else if upper.starts_with("LSUB") {
                format!("* LSUB () \"/\" \"INBOX\"\r\n{tag} OK done\r\n")
            } else if upper.starts_with("LOGOUT") {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = sock
                    .write_all(format!("* BYE\r\n{tag} OK done\r\n").as_bytes())
                    .await;
                return;
            } else {
                // LOGIN, CAPABILITY, NOOP, UID STORE, UID MOVE: all simply done.
                format!("{tag} OK done\r\n")
            };
            if sock.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

fn engine(port: u16, store: Arc<Store>) -> ImapEngine {
    let auth = ImapAuth {
        username: ME.to_owned(),
        credential: mail_proto::Credential::password("s3cr3t".to_owned()),
        sasl: vec![SaslMech::Plain],
    };
    let backend = ImapBackend::new(
        acct_account(),
        caps(),
        Box::new(move |authenticate, commands: Vec<ImapCommand>| {
            let mut all = Vec::new();
            if authenticate == Authenticate::First {
                all.push(ImapCommand::Login);
            }
            all.extend(commands);
            ImapSession::new(auth.clone(), all)
        }),
    );
    ImapEngine::new(
        acct_account(),
        plan(port),
        backend,
        store,
        mail_core::Vault::in_memory(),
    )
}

async fn one_pass(port: u16, store: &Arc<Store>) -> AccountReport {
    let mut engine = engine(port, store.clone());
    let account = mail_logic::accounts::Configured {
        id: acct_account(),
        address: ME.to_owned(),
        plan: plan(port),
        caps: caps(),
        keep: mail_logic::offline::Keep::Bodies,
        every: mail_logic::offline::Every::default(),
        window: mail_logic::offline::Window::default(),
        remove: mail_logic::offline::Remove::default(),
        junk: mail_logic::junk::Policy::default(),
    };
    let inbox = vec![MailboxRef {
        account: acct_account(),
        path: "INBOX".to_owned(),
    }];
    let cancel = CancellationToken::new();
    match sync::drive(&mut engine, &account, &inbox, &cancel, Timestamp::now()).await {
        PassEnd::Finished(report) => report,
        other => panic!("the pass did not run to its end: {other:?}"),
    }
}

fn commands_like(heard: &Heard, what: &str) -> Vec<String> {
    heard
        .lock()
        .unwrap()
        .iter()
        .filter_map(|l| l.split_once(' ').map(|(_, rest)| rest.to_owned()))
        .filter(|rest| rest.starts_with(what))
        .collect()
}

#[tokio::test]
async fn a_rule_acts_on_mail_the_pass_it_arrives_and_the_server_hears_it_once() {
    let drop: Maildrop = Arc::new(Mutex::new(vec![(
        1,
        raw(1, "Old <news@lists.example>", "before the rule"),
    )]));
    let heard: Heard = Arc::default();
    let port = serve(drop.clone(), heard.clone()).await;
    let (_dir, store) = mail_core::fixtures::seed::open().await;
    let store = Arc::new(store);
    configure(&store, acct_account(), &plan(port), &caps()).await;

    // A pass before any rule: the old newsletter is simply fetched.
    one_pass(port, &store).await;
    run(
        &store,
        &[
            "rules",
            "add",
            "News",
            "from:lists.example",
            "--read",
            "--archive",
        ],
    )
    .await
    .unwrap();

    // New mail: one the rule matches, one it does not.
    drop.lock().unwrap().extend([
        (2, raw(2, "News <news@lists.example>", "this week")),
        (3, raw(3, "Ada <ada@example.test>", "lunch")),
    ]);
    let report = one_pass(port, &store).await;
    assert_eq!(report.counts.ruled.len(), 1, "{:?}", report.counts.ruled);
    assert_eq!(report.counts.ruled[0].1, vec!["News".to_owned()]);

    // Told the server as a person archiving and reading it would have: in this same pass, and
    // about the new message only — never the one that was there before the rule.
    assert_eq!(
        commands_like(&heard, "UID STORE"),
        ["UID STORE 2 +FLAGS (\\Seen)"]
    );
    assert_eq!(
        commands_like(&heard, "UID MOVE"),
        ["UID MOVE 2 \"Archive\""]
    );

    // A later pass finds nothing new and asks nothing more.
    let report = one_pass(port, &store).await;
    assert!(report.counts.ruled.is_empty());
    assert_eq!(commands_like(&heard, "UID STORE").len(), 1);
    assert_eq!(commands_like(&heard, "UID MOVE").len(), 1);
}

/// A pass that ended after storing new mail and before acting on it, as one stopped or cut off
/// does: the next pass acts on that mail and says it arrived, and the one after does neither.
#[tokio::test]
async fn mail_a_pass_stored_and_never_judged_is_judged_by_the_next() {
    let drop: Maildrop = Arc::new(Mutex::new(vec![(
        1,
        raw(1, "News <news@lists.example>", "this week"),
    )]));
    let port = serve(drop, Arc::default()).await;
    let (_dir, store) = mail_core::fixtures::seed::open().await;
    let store = Arc::new(store);
    configure(&store, acct_account(), &plan(port), &caps()).await;
    run(
        &store,
        &["rules", "add", "News", "from:lists.example", "--archive"],
    )
    .await
    .unwrap();
    let inbox = MailboxRef {
        account: acct_account(),
        path: "INBOX".to_owned(),
    };
    let cancel = CancellationToken::new();
    let stored = engine(port, store.clone())
        .sync(&inbox, &cancel, some_time_ago(), 10)
        .await
        .unwrap();
    assert_eq!(stored.arrived.len(), 1);

    let report = one_pass(port, &store).await;
    assert_eq!(report.counts.ruled.len(), 1, "{:?}", report.counts.ruled);
    assert_eq!(report.counts.arrived, stored.arrived);
    let report = one_pass(port, &store).await;
    assert!(report.counts.ruled.is_empty() && report.counts.arrived.is_empty());
}

/// Longer ago than a pass leaves its new mail unheld, so what was stored then was left behind.
fn some_time_ago() -> Timestamp {
    Timestamp::now() - jiff::SignedDuration::from_mins(31)
}

/// Rules that cannot be read stop no mail from being announced, and it is announced once: when
/// they can be again, it is judged and nothing more is said.
#[tokio::test]
async fn mail_that_could_not_be_judged_is_announced_once_and_judged_later() {
    let drop: Maildrop = Arc::new(Mutex::new(vec![(
        1,
        raw(1, "News <news@lists.example>", "this week"),
    )]));
    let port = serve(drop, Arc::default()).await;
    let (_dir, store) = mail_core::fixtures::seed::open().await;
    let store = Arc::new(store);
    configure(&store, acct_account(), &plan(port), &caps()).await;
    let add = ["rules", "add", "News", "from:lists.example", "--archive"];
    run(&store, &add).await.unwrap();
    mail_core::fixtures::seed::unreadable_rules(&store).await;

    let report = one_pass(port, &store).await;
    assert_eq!(report.counts.arrived.len(), 1, "{:?}", report.trouble);
    assert_eq!(report.trouble.len(), 1, "{:?}", report.trouble);
    let report = one_pass(port, &store).await;
    assert!(report.counts.arrived.is_empty(), "announced again");
}

/// `mailo reply` to a message a sync left by its headers downloads it, then quotes it.
#[tokio::test]
async fn replying_to_a_message_held_by_its_headers_downloads_it_first() {
    let drop: Maildrop = Arc::new(Mutex::new(vec![(5, raw(5, "ada@example.test", "figures"))]));
    let port = serve(drop, Heard::default()).await;
    let (_dir, store) = mail_core::fixtures::seed::open().await;
    let store = Arc::new(store);
    configure(&store, acct_account(), &plan(port), &caps()).await;
    mail_core::fixtures::seed::add_identity(&store, &acct_account(), ME, IsDefault::Default).await;
    mail_core::fixtures::seed::folders(&store, &acct_account(), &["INBOX"]).await;
    // By its headers alone, as a pass leaves a message it has not downloaded yet.
    let id = MessageId::generate();
    let message = Message {
        id,
        thread: ThreadId::generate(),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("5@example.test").unwrap()),
        date: now(),
        from: Some(Address {
            name: None,
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![Address {
            name: None,
            email: ME.parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: "figures".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("5@example.test"),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    let headers = mail_core::fixtures::seed::put_blob(&store, b"headers").await;
    mail_core::write::ingest(
        &store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: None,
            messages: vec![Fetched {
                remote: RemoteRef::Imap {
                    mailbox: "INBOX".to_owned(),
                    uidvalidity: 42,
                    uid: 5,
                },
                key: message.key.clone(),
                raw: headers,
                message,
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        now(),
    )
    .await
    .unwrap();
    let message = id;
    let vault = mail_core::Vault::in_memory();
    mail_core::fixtures::keep_password(&vault, &acct_account(), "s3cr3t")
        .await
        .unwrap();
    let mail = crate::cli_mail::mail_at(&store, now()).with_vault(vault);
    let args = ["reply".to_owned(), message.to_string()];

    cli::run(&mail, &crate::cli_mail::parse(&args).unwrap())
        .await
        .unwrap();

    let held = mail_core::fixtures::in_read!(store, |read| {
        mail_core::read::message(&mut read, message)
            .await
            .unwrap()
            .unwrap()
    });
    assert!(
        held.body
            .text()
            .is_some_and(|text| text.contains("body of 5")),
        "{:?}",
        held.body
    );
}
