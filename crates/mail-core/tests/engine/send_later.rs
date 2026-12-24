//! Send later, against a submission server on a real socket: held until its time, stamped with
//! the moment it leaves, and woken for by a watch that would otherwise sleep through it.
//!
//! The incoming side is a stub backend over a socket that never says anything, which is what an
//! IDLE with no new mail looks like from here: the only way out of the wait is the outbox.

use crate::fixture::{IDENTITY, acct_account, seed_identity};
use jiff::{SignedDuration, Timestamp};
use mail_core::engine::AccountEngine;
use mail_core::engine::Cadence;
use mail_core::fixtures::{in_read, seed};
use mail_core::runtime::Woke;
use mail_core::secrets::Credential;
use mail_core::secrets::SecretText;
use mail_core::{Store, read};
use mail_domain::mime::posting;
use mail_domain::*;
use mail_proto::{Backend, IoNeed, IoReady, Progress, ProtoOutcome};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// When the message was written and frozen.
fn written() -> Timestamp {
    jiff::civil::date(2026, 9, 24)
        .at(17, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

/// When it was asked to leave.
fn leaves() -> Timestamp {
    jiff::civil::date(2026, 9, 25)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

/// What the submission server was given: the `DATA` payloads, in order.
type Delivered = Arc<Mutex<Vec<String>>>;

/// EHLO, AUTH PLAIN, the envelope, DATA, QUIT — and a record of every message accepted.
async fn smtp() -> (u16, Delivered) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let delivered: Delivered = Arc::default();
    let seen = delivered.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let (read, mut write) = sock.into_split();
                let mut lines = BufReader::new(read).lines();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = write.write_all(b"220 smtp.example ESMTP\r\n").await;
                let (mut data, mut body) = (false, String::new());
                while let Ok(Some(line)) = lines.next_line().await {
                    if data {
                        if line == "." {
                            data = false;
                            seen.lock().unwrap().push(std::mem::take(&mut body));
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "the fake server's client may have hung up first"
                            )]
                            let _ = write.write_all(b"250 2.0.0 queued\r\n").await;
                        } else {
                            body.push_str(line.strip_prefix('.').unwrap_or(&line));
                            body.push_str("\r\n");
                        }
                        continue;
                    }
                    let upper = line.to_uppercase();
                    let reply: &[u8] = if upper.starts_with("EHLO") {
                        b"250-smtp.example\r\n250 AUTH PLAIN\r\n"
                    } else if upper.starts_with("AUTH") {
                        b"235 2.7.0 ok\r\n"
                    } else if upper.starts_with("DATA") {
                        data = true;
                        b"354 go on\r\n"
                    } else if upper.starts_with("QUIT") {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "the fake server's client may have hung up first"
                        )]
                        let _ = write.write_all(b"221 bye\r\n").await;
                        return;
                    } else {
                        b"250 2.1.0 ok\r\n"
                    };
                    if write.write_all(reply).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, delivered)
}

/// A port that accepts and never says a word: an IDLE with nothing to report.
fn silent() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for sock in listener.incoming() {
            match sock {
                Ok(sock) => held.push(sock),
                Err(_) => return,
            }
        }
    });
    port
}

/// Parks every `Watch` on a read that never completes, and records being interrupted.
struct Parked {
    caps: AccountCaps,
    interrupted: Arc<Mutex<bool>>,
}

impl Backend for Parked {
    fn begin(&mut self, op: ProtoOp) -> Progress<ProtoOutcome> {
        match op {
            ProtoOp::Watch { .. } => Progress::Need(vec![IoNeed::Read]),
            _ => Progress::Done(ProtoOutcome::Applied),
        }
    }

    fn feed(&mut self, ready: IoReady) -> Progress<ProtoOutcome> {
        if ready == IoReady::Interrupt {
            *self.interrupted.lock().unwrap() = true;
            return Progress::Done(ProtoOutcome::Applied);
        }
        Progress::Need(vec![IoNeed::Read])
    }

    fn caps(&self) -> &AccountCaps {
        &self.caps
    }
}

fn caps(watch: WatchMode) -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch,
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: written(),
    }
}

fn identity() -> Identity {
    Identity {
        id: IDENTITY,
        account: acct_account(),
        from: Address {
            name: None,
            email: "me@example.test".parse().unwrap(),
        },
        reply_to: None,
        signature: None,
        default: IsDefault::Default,
    }
}

struct Fixture {
    store: Arc<Store>,
    engine: AccountEngine<Parked>,
    interrupted: Arc<Mutex<bool>>,
    delivered: Delivered,
    _dir: tempfile::TempDir,
}

async fn fixture(watch: WatchMode) -> Fixture {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
    seed_identity(&store).await;
    let secrets = mail_core::secrets::Vault::in_memory();
    secrets
        .blocking_set(
            &mail_core::secrets::Entry::new(
                &acct_account(),
                mail_core::secrets::Slot::IncomingPassword,
            ),
            &Credential::Password(SecretText::new("s3cr3t".to_owned())),
        )
        .unwrap();
    let (smtp_port, delivered) = smtp().await;
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: silent(),
            tls: Tls::Plaintext,
        }),
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: smtp_port,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: vec![identity()],
    };
    let interrupted = Arc::new(Mutex::new(false));
    let engine = AccountEngine::new(
        acct_account(),
        plan,
        Parked {
            caps: caps(watch),
            interrupted: interrupted.clone(),
        },
        store.clone(),
        secrets.clone(),
    )
    .with_cadence(Cadence {
        outbox: Duration::from_millis(50),
        ..Cadence::default()
    });
    Fixture {
        store,
        engine,
        interrupted,
        delivered,
        _dir: dir,
    }
}

/// Write a draft at [`written`], freeze it, and queue it to leave at `at` — what
/// `compose::queue` does with `Leaves::At`.
async fn schedule(store: &Store, at: Timestamp) -> Draft {
    let draft = Draft {
        id: DraftId::generate(),
        account: acct_account(),
        identity: IDENTITY,
        to: vec![Address {
            name: None,
            email: "you@example.test".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: "first thing".to_owned(),
        in_reply_to: None,
        forward_of: None,
        text: "good morning".to_owned(),
        html: None,
        attachments: vec![],
        receipt: ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        priority: mail_domain::Priority::Normal,
        delivery: mail_domain::DeliveryReport::Unrequested,
        automatic: false,
        state: SendState::Editing,
        updated: written(),
    };
    let post = posting(&draft, &identity(), None, &[]).unwrap();
    let mut write = store.write().await.unwrap();
    mail_core::write::apply(
        &mut write,
        &acct_account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftUpsert(Box::new(draft.clone()))],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let raw = mail_store::blob::put(&mut write, &post.message)
        .await
        .unwrap();
    mail_core::write::enqueue(
        &mut write,
        &acct_account(),
        RemoteIntent::Send {
            draft: draft.id,
            raw,
            mail_from: post.mail_from,
            rcpt_to: post.rcpt_to,
            delivery: mail_domain::DeliveryReport::Unrequested,
        },
        &Patch {
            id: ChangeId::generate(),
            changes: Vec::new(),
        },
        None,
        at,
    )
    .await
    .unwrap()
    .unwrap();
    mail_store::draft::set_state(
        &mut write,
        draft.id,
        &SendState::Scheduled { at },
        written(),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    draft
}

/// Where the draft `id` is in its sending.
async fn sent_state(store: &Store, id: DraftId) -> SendState {
    in_read!(store, |reader| read::draft(&mut reader, id)
        .await
        .unwrap()
        .unwrap()
        .state)
}

fn date_header(message: &str) -> Option<&str> {
    message
        .lines()
        .take_while(|line| !line.is_empty())
        .find_map(|line| line.strip_prefix("Date: "))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_send_waits_for_its_time_and_then_goes() {
    let mut it = fixture(WatchMode::Idle).await;
    let draft = schedule(&it.store, leaves()).await;
    let cancel = CancellationToken::new();

    let early = it
        .engine
        .drain_outbox(&cancel, leaves() - SignedDuration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(early.submitted, 0, "it left early");
    assert_eq!(early.still_queued, 1, "and must be reported as waiting");
    assert!(it.delivered.lock().unwrap().is_empty());
    assert_eq!(
        sent_state(&it.store, draft.id).await,
        SendState::Scheduled { at: leaves() }
    );

    let due = it.engine.drain_outbox(&cancel, leaves()).await.unwrap();
    assert_eq!(due.submitted, 1, "{due:?}");
    assert_eq!(it.delivered.lock().unwrap().len(), 1);
    // The fixture's server names no Sent mailbox, so the copy is kept here, as a message.
    let state = sent_state(&it.store, draft.id).await;
    assert!(
        matches!(state, SendState::Sent { at, message: Some(_) } if at == leaves()),
        "{state:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_date_it_carries_is_when_it_left_not_when_it_was_written() {
    let mut it = fixture(WatchMode::Idle).await;
    schedule(&it.store, leaves()).await;
    let cancel = CancellationToken::new();
    // Later than asked, as after a night with the lid shut.
    let left = leaves() + SignedDuration::from_mins(40);
    it.engine.drain_outbox(&cancel, left).await.unwrap();

    let delivered = it.delivered.lock().unwrap();
    let message = delivered.first().expect("delivered");
    assert_eq!(
        date_header(message),
        Some(
            jiff::fmt::rfc2822::to_string(&left.to_zoned(jiff::tz::TimeZone::UTC))
                .unwrap()
                .as_str()
        ),
        "{message}"
    );
    assert_eq!(
        message.matches("\r\nDate: ").count() + usize::from(message.starts_with("Date: ")),
        1,
        "one Date, not two: {message}"
    );
    // Everything else is what was frozen: the body and the subject are untouched.
    assert!(message.contains("Subject: first thing"), "{message}");
    assert!(message.contains("good morning"), "{message}");
}

/// Wait with a poll interval far longer than the test, for a send due in a moment.
async fn woken_for(
    mode: WatchMode,
) -> (
    Result<Woke, mail_core::runtime::RuntimeError>,
    Duration,
    bool,
) {
    let mut it = fixture(mode).await;
    // The clock starts where the due time is taken, not after the send is filed: on a loaded
    // runner filing it took over 100 ms, and a wake exactly on time then read as early.
    let started = Instant::now();
    let soon = Timestamp::now() + SignedDuration::from_millis(300);
    schedule(&it.store, soon).await;
    let cancel = CancellationToken::new();
    let inbox = MailboxRef {
        account: acct_account(),
        path: "INBOX".to_owned(),
    };
    let woke = tokio::time::timeout(
        Duration::from_secs(10),
        it.engine.wait(&inbox, &cancel, Duration::from_secs(300)),
    )
    .await
    .expect("the wait slept through a send that came due");
    let interrupted = *it.interrupted.lock().unwrap();
    (woke, started.elapsed(), interrupted)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watch_parked_in_idle_comes_back_for_a_send_that_came_due() {
    let (woke, took, interrupted) = woken_for(WatchMode::Idle).await;
    assert_eq!(woke.unwrap(), Woke::Due);
    assert!(
        took >= Duration::from_millis(250),
        "woke before the send was due: {took:?}"
    );
    assert!(took < Duration::from_secs(3), "woke late: {took:?}");
    assert!(
        interrupted,
        "the IDLE was dropped rather than ended in protocol"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watch_that_polls_comes_back_for_it_too() {
    let (woke, took, _) = woken_for(WatchMode::Poll {
        every: Duration::from_secs(300),
    })
    .await;
    assert_eq!(woke.unwrap(), Woke::Due);
    assert!(took >= Duration::from_millis(250), "{took:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_scheduled_while_the_watch_waits_is_noticed() {
    // Another process — `mailo send --at` in a terminal — queues it after the watch has already
    // looked at the outbox and gone to sleep.
    let mut it = fixture(WatchMode::Idle).await;
    let store = it.store.clone();
    let cancel = CancellationToken::new();
    let inbox = MailboxRef {
        account: acct_account(),
        path: "INBOX".to_owned(),
    };
    let later = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        schedule(&store, Timestamp::now() + SignedDuration::from_millis(150)).await;
    });
    let woke = tokio::time::timeout(
        Duration::from_secs(10),
        it.engine.wait(&inbox, &cancel, Duration::from_secs(300)),
    )
    .await
    .expect("a send queued during the wait was never noticed");
    later.await.unwrap();
    assert_eq!(woke.unwrap(), Woke::Due);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_due_means_the_watch_waits_out_its_interval() {
    let mut it = fixture(WatchMode::Poll {
        every: Duration::from_millis(200),
    })
    .await;
    // Due long after the interval: the interval ends the wait, not the send.
    schedule(&it.store, Timestamp::now() + SignedDuration::from_hours(1)).await;
    let cancel = CancellationToken::new();
    let inbox = MailboxRef {
        account: acct_account(),
        path: "INBOX".to_owned(),
    };
    let woke = it
        .engine
        .wait(&inbox, &cancel, Duration::from_millis(200))
        .await;
    assert_eq!(woke.unwrap(), Woke::Interval);
    assert!(it.delivered.lock().unwrap().is_empty());
}
