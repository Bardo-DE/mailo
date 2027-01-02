//! Sending a message over a real socket: outbox, engine, SMTP session, transport, server.
//!
//! The server here records what it was actually told, because the two things most worth
//! checking are invisible from the client's side: that every recipient was named in the
//! envelope, and that the blind ones were named *nowhere else*.

use crate::fixture::{IDENTITY, acct_account, now, pop3_engine, pop3_sync};
use mail_auth::Credential;
use mail_auth::SecretText;
use mail_auth::tokens::{AfterRefusal, Stored, Token, TokenSource};
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::Pop3Engine;
use mail_core::{Store, read};
use mail_domain::mime::{Posting, posting};
use mail_domain::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const PASSWORD: &str = "s3cr3t";

/// What the server was told, in order.
#[derive(Debug, Default)]
struct Transcript {
    commands: Vec<String>,
    /// The `DATA` payload, after the server un-stuffed it.
    body: String,
    /// Every payload accepted, in order, across every connection.
    bodies: Vec<String>,
    /// How many connections the client opened.
    connections: usize,
    /// The most messages the server takes on one connection before it answers the next
    /// `MAIL FROM` with a 421 and closes, as a server that caps a session does. `None` for no cap.
    per_connection: Option<usize>,
    /// Whether `EHLO` lists `DSN` (RFC 3461).
    dsn: bool,
    /// A command, by its beginning, and the reply the server gives it instead of its own: a
    /// refusal for the outbox to settle.
    refuse: Option<(&'static str, &'static str)>,
    /// Which message, counted from one on its connection, the server takes whole and then hangs up
    /// on without a word.
    hangs_up_on: Option<usize>,
    /// A command, by its beginning, or `.` for the end of a message, at which the person stops the
    /// client. The server answers it a little later.
    stopped_at: Option<(&'static str, CancellationToken)>,
}

impl Transcript {
    fn rcpt_to(&self) -> Vec<String> {
        self.commands
            .iter()
            .filter_map(|c| c.strip_prefix("RCPT TO:<"))
            .filter_map(|c| c.strip_suffix('>'))
            .map(str::to_owned)
            .collect()
    }

    fn mail_from(&self) -> Option<String> {
        self.commands.iter().find_map(|c| {
            c.strip_prefix("MAIL FROM:<")
                .and_then(|rest| rest.split('>').next())
                .map(str::to_owned)
        })
    }
}

type Shared = Arc<Mutex<Transcript>>;

/// A submission server on a real socket: EHLO, AUTH PLAIN, the envelope, DATA, QUIT.
async fn serve(seen: Shared) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(session(sock, seen.clone()));
        }
    });
    port
}

async fn session(sock: tokio::net::TcpStream, seen: Shared) {
    let (read, mut write) = sock.into_split();
    let mut lines = BufReader::new(read).lines();
    let (cap, dsn, refuse, hangs_up_on, stopped_at) = {
        let mut seen = seen.lock().unwrap();
        seen.connections += 1;
        let stopped_at = seen.stopped_at.clone();
        (
            seen.per_connection,
            seen.dsn,
            seen.refuse,
            seen.hangs_up_on,
            stopped_at,
        )
    };
    let stop = async |heard: &str| {
        if let Some((at, client)) = &stopped_at
            && heard.starts_with(at)
        {
            client.cancel();
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    };
    let mut accepted = 0;

    if write
        .write_all(b"220 smtp.example ESMTP ready\r\n")
        .await
        .is_err()
    {
        return;
    }

    let mut in_data = false;
    let mut body = String::new();
    while let Ok(Some(line)) = lines.next_line().await {
        if in_data {
            if line == "." {
                in_data = false;
                accepted += 1;
                {
                    let mut seen = seen.lock().unwrap();
                    seen.bodies.push(body.clone());
                    seen.body = std::mem::take(&mut body);
                }
                if hangs_up_on == Some(accepted) {
                    return;
                }
                stop(".").await;
                if write
                    .write_all(b"250 2.0.0 Ok: queued as ABC123\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                continue;
            }
            // Un-stuff, exactly as a real server must: the client doubles a leading dot so it
            // cannot be mistaken for the terminator.
            let unstuffed = line.strip_prefix('.').unwrap_or(&line);
            body.push_str(unstuffed);
            body.push_str("\r\n");
            continue;
        }

        let upper = line.to_uppercase();
        // Recorded before the reply, and without the AUTH argument: that argument is the
        // password, and a test fixture that logs it is a test fixture that leaks it.
        let recorded = if upper.starts_with("AUTH ") {
            upper
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            line.clone()
        };
        seen.lock().unwrap().commands.push(recorded);
        stop(&upper).await;

        let refused = refuse.filter(|(verb, _)| upper.starts_with(verb));
        let reply = if let Some((_, reply)) = refused {
            format!("{reply}\r\n")
        } else if upper.starts_with("EHLO") {
            let dsn = if dsn { "250-DSN\r\n" } else { "" };
            format!(
                "250-smtp.example\r\n250-SIZE 35882577\r\n250-8BITMIME\r\n{dsn}250 AUTH PLAIN LOGIN\r\n"
            )
        } else if upper.starts_with("AUTH PLAIN") {
            "235 2.7.0 Accepted\r\n".to_owned()
        } else if upper.starts_with("MAIL FROM") && cap == Some(accepted) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the fake server's client may have hung up first"
            )]
            let _ = write
                .write_all(b"421 4.7.0 Too many messages on one connection\r\n")
                .await;
            return;
        } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
            "250 2.1.0 Ok\r\n".to_owned()
        } else if upper.starts_with("DATA") {
            in_data = true;
            "354 End data with <CR><LF>.<CR><LF>\r\n".to_owned()
        } else if upper.starts_with("QUIT") {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the fake server's client may have hung up first"
            )]
            let _ = write.write_all(b"221 2.0.0 Bye\r\n").await;
            return;
        } else {
            "500 5.5.2 Unrecognized command\r\n".to_owned()
        };
        if write.write_all(reply.as_bytes()).await.is_err() {
            return;
        }
    }
}

fn identity() -> Identity {
    Identity {
        id: IDENTITY,
        account: acct_account(),
        from: Address {
            name: Some("Me".to_owned()),
            email: "me@example.test".parse().unwrap(),
        },
        reply_to: None,
        signature: None,
        default: IsDefault::Default,
    }
}

fn plan(smtp_port: u16, pop_port: u16) -> AccountPlan {
    AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Pop3 {
            endpoint: Endpoint {
                host: "127.0.0.1".to_owned(),
                port: pop_port,
                tls: Tls::Plaintext,
            },
            leave: LeaveOnServer::Keep,
        },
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
    }
}

fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Yes,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: now(),
    }
}

/// A draft to three people, one of them blind.
fn draft() -> Draft {
    Draft {
        id: DraftId::generate(),
        account: acct_account(),
        identity: IDENTITY,
        to: vec![Address {
            name: Some("Bea".to_owned()),
            email: "bea@example.test".parse().unwrap(),
        }],
        cc: vec![Address {
            name: None,
            email: "cara@example.test".parse().unwrap(),
        }],
        bcc: vec![Address {
            name: None,
            email: "uma@example.test".parse().unwrap(),
        }],
        subject: "lunch on friday".to_owned(),
        in_reply_to: None,
        forward_of: None,
        text: "Shall we say one o'clock?\r\n.a line that needs stuffing\r\n".to_owned(),
        html: None,
        attachments: Vec::new(),
        receipt: ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        priority: mail_domain::Priority::Normal,
        delivery: mail_domain::DeliveryReport::Unrequested,
        original: None,
        automatic: false,
        state: SendState::Editing,
        updated: now(),
    }
}

struct Sending {
    store: Arc<Store>,
    engine: Pop3Engine,
    draft: Draft,
    _dir: tempfile::TempDir,
}

/// Everything up to the moment the user presses send.
async fn compose(smtp_port: u16) -> Sending {
    // The incoming port is closed: if the engine routes a Submit to POP3, the test fails by
    // connection refused rather than by accident.
    let it = open(smtp_port, 1, None).await;
    queue(&it.store, &it.draft, None).await;
    it
}

/// Pressing send on `draft`, answering `parent` when it is a reply: build the bytes and the
/// envelope together, freeze the bytes in the blob store, and queue the submission. Everything
/// after this point is the outbox's problem, which is what makes sending survive a restart.
async fn queue(store: &Store, draft: &Draft, parent: Option<&Message>) {
    let post = posting(draft, &identity(), parent, &[]).expect("the draft has recipients");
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
    submission(&mut write, draft.id, &post).await;
    mail_store::draft::set_state(&mut write, draft.id, &SendState::Queued, now())
        .await
        .unwrap();
    write.commit().await.unwrap();
}

/// Queue `post` as the submission of `draft`.
async fn submission(write: &mut mail_store::Write, draft: DraftId, post: &Posting) {
    let raw = mail_store::blob::put(write, &post.message).await.unwrap();
    mail_core::write::enqueue(
        write,
        &acct_account(),
        RemoteIntent::Send {
            draft,
            raw,
            mail_from: post.mail_from.clone(),
            rcpt_to: post.rcpt_to.clone(),
            delivery: post.delivery,
        },
        &Patch {
            id: ChangeId::generate(),
            changes: Vec::new(),
        },
        None,
        now(),
    )
    .await
    .unwrap()
    .expect("a submission is always queued");
}

/// Where the draft `id` is in its sending.
async fn state_of(store: &Store, id: DraftId) -> SendState {
    in_read!(store, |reader| read::draft(&mut reader, id)
        .await
        .unwrap()
        .unwrap()
        .state)
}

/// The message `id`, as held here.
async fn held(store: &Store, id: MessageId) -> Message {
    in_read!(store, |reader| read::message(&mut reader, id)
        .await
        .unwrap()
        .unwrap())
}

/// How many conversations have a message in `role`.
async fn in_role(store: &Store, role: MailboxRole) -> u64 {
    in_read!(store, |reader| mail_store::filter::count(
        &mut reader,
        &Filter::InMailbox(role),
        &mail_store::thread::Scope::account(&acct_account()),
        now()
    )
    .await
    .unwrap())
}

/// The largest message the sending server said it takes.
async fn send_limit(store: &Store) -> Option<u64> {
    in_read!(store, |reader| mail_store::account::send_limit(
        &mut reader,
        &acct_account()
    )
    .await
    .unwrap())
}

/// The account, its store and its engine, with a draft written and nothing queued yet.
/// An engine for the account of `store`, signed in with the password unless `tokens` say otherwise.
fn engine_on(
    store: &Arc<Store>,
    plan: AccountPlan,
    tokens: Option<Arc<dyn TokenSource>>,
) -> Pop3Engine {
    let secrets = mail_auth::Vault::in_memory();
    secrets
        .blocking_set(
            &mail_auth::Entry::new(&acct_account(), mail_auth::Slot::IncomingPassword),
            &Credential::Password(SecretText::new(PASSWORD.to_owned())),
        )
        .unwrap();
    let tokens = tokens.unwrap_or_else(|| Arc::new(Stored::new(acct_account(), &plan, secrets)));
    pop3_engine(plan, caps(), store, tokens)
}

async fn open(smtp_port: u16, pop_port: u16, tokens: Option<Arc<dyn TokenSource>>) -> Sending {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
    in_write!(store, |write| mail_store::account::insert_identity(
        &mut write,
        &identity()
    )
    .await
    .unwrap());

    let engine = engine_on(&store, plan(smtp_port, pop_port), tokens);
    let draft = draft();
    Sending {
        store,
        engine,
        draft,
        _dir: dir,
    }
}

/// One queued message, one drain, and each thing worth checking about what the server got:
/// the report, the envelope, the bytes past a dotted line, and the draft marked sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_message_is_submitted_whole() {
    let seen: Shared = Arc::new(Mutex::new(Transcript::default()));
    let port = serve(seen.clone()).await;
    let mut it = compose(port).await;
    let cancel = CancellationToken::new();

    assert_eq!(
        state_of(&it.store, it.draft.id).await,
        SendState::Queued,
        "precondition: the draft is queued"
    );
    in_write!(it.store, |write| mail_store::account::put_caps(
        &mut write,
        &acct_account(),
        &caps()
    )
    .await
    .unwrap());
    assert_eq!(send_limit(&it.store).await, None);
    let report = it
        .engine
        .drain_outbox(&cancel, now())
        .await
        .expect("the drain reaches the submission server");

    // The report.
    assert_eq!(
        report.submitted, 1,
        "report: nothing was submitted: {report:?}"
    );
    assert_eq!(report.outbox_settled, 1, "report: settled");
    // The `SIZE` the server's `EHLO` named is kept, for the composer to measure against.
    assert_eq!(
        send_limit(&it.store).await,
        Some(35_882_577),
        "the server's SIZE"
    );
    assert_eq!(
        report.still_queued, 0,
        "report: a delivered message must not still be reported as waiting"
    );
    assert!(
        report.needs_attention.is_empty(),
        "report: {:?}",
        report.needs_attention
    );

    {
        let seen = seen.lock().unwrap();
        // The session.
        assert_eq!(
            seen.mail_from().as_deref(),
            Some("me@example.test"),
            "session: MAIL FROM"
        );
        assert!(
            seen.commands.iter().any(|c| c.starts_with("EHLO")),
            "session: no EHLO: {:?}",
            seen.commands
        );
        assert!(
            seen.commands.iter().any(|c| c == "AUTH PLAIN"),
            "session: the session did not authenticate: {:?}",
            seen.commands
        );

        // The envelope, end to end: the bytes carry no `Bcc:`. Both halves fail silently and in
        // opposite directions, so both are asserted against what the server actually received.
        let mut rcpt = seen.rcpt_to();
        rcpt.sort();
        assert_eq!(
            rcpt,
            vec![
                "bea@example.test".to_owned(),
                "cara@example.test".to_owned(),
                "uma@example.test".to_owned(),
            ],
            "envelope: it must carry every recipient, blind ones included"
        );
        let body = seen.body.to_lowercase();
        assert!(
            !body.contains("bcc:"),
            "envelope: a Bcc header reached the server:\n{}",
            seen.body
        );
        assert!(
            !body.contains("uma@example.test"),
            "envelope: the blind address appears in the transmitted message:\n{}",
            seen.body
        );
        // The message really did carry its visible recipients, so the absence above is the
        // header being omitted rather than the whole envelope being empty.
        assert!(
            body.contains("bea@example.test"),
            "envelope: visible recipient missing:\n{}",
            seen.body
        );

        // Byte for byte. The body opens a line with a dot, which is the terminator. The client
        // stuffs it and the server un-stuffs it; get either wrong and the message is silently
        // truncated there.
        assert!(
            seen.body.contains(".a line that needs stuffing"),
            "bytes: the dotted line did not survive:\n{}",
            seen.body
        );
        assert!(
            seen.body.contains("Shall we say one o'clock?"),
            "bytes: the body was truncated at the dotted line:\n{}",
            seen.body
        );
        assert!(
            body.contains("subject: lunch on friday"),
            "bytes: subject missing:\n{}",
            seen.body
        );
    }

    // The draft.
    match state_of(&it.store, it.draft.id).await {
        SendState::Sent { at, message } => {
            assert_eq!(at, now(), "draft: sent at");
            // SMTP reports acceptance, not where a copy was filed. A POP3 account has nowhere
            // for one to be filed, so the copy is the one kept here.
            let kept = held(
                &it.store,
                message.expect("draft: a POP3 send keeps its copy"),
            )
            .await;
            assert_eq!(
                kept.mailbox,
                MailboxRole::Sent,
                "draft: the copy is in Sent"
            );
        }
        other => panic!("draft: did not reach Sent: {other:?}"),
    }
}

/// The account with three messages queued, subjects `first`, `second` and `third`, in that order.
async fn three_queued(smtp_port: u16) -> Sending {
    let it = open(smtp_port, 1, None).await;
    for subject in ["first", "second", "third"] {
        let one = Draft {
            id: DraftId::generate(),
            subject: subject.to_owned(),
            ..draft()
        };
        queue(&it.store, &one, None).await;
    }
    it
}

/// The subject of each message the server accepted, in the order it accepted them.
fn accepted(seen: &Transcript) -> Vec<String> {
    seen.bodies
        .iter()
        .filter_map(|body| {
            body.lines()
                .find_map(|line| line.strip_prefix("Subject: "))
                .map(str::to_owned)
        })
        .collect()
}

/// How many of the commands the server heard begin with `verb`.
fn heard(seen: &Transcript, verb: &str) -> usize {
    seen.commands.iter().filter(|c| c.starts_with(verb)).count()
}

/// A draft that asks for delivery reports has each `RCPT TO` ask for them where the server lists
/// `DSN`, and is submitted without them, and without complaint, where it does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delivery_receipt_reaches_rcpt_to_where_the_server_offers_dsn() {
    for dsn in [true, false] {
        let seen: Shared = Arc::new(Mutex::new(Transcript {
            dsn,
            ..Transcript::default()
        }));
        let port = serve(seen.clone()).await;
        let it = open(port, 1, None).await;
        let asking = Draft {
            delivery: DeliveryReport::Requested,
            original: None,
            automatic: false,
            ..it.draft.clone()
        };
        queue(&it.store, &asking, None).await;
        let mut it = it;
        let cancel = CancellationToken::new();
        let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
        assert_eq!(report.submitted, 1, "DSN offered: {dsn}: {report:?}");

        let seen = seen.lock().unwrap();
        let rcpt: Vec<&String> = seen
            .commands
            .iter()
            .filter(|c| c.starts_with("RCPT TO"))
            .collect();
        assert!(!rcpt.is_empty(), "{:?}", seen.commands);
        for command in rcpt {
            assert_eq!(
                command.contains(" NOTIFY=SUCCESS,FAILURE "),
                dsn,
                "DSN offered: {dsn}: {command}"
            );
        }
    }
}

/// A drain of three messages signs in once and sends all three on that connection, then says
/// `QUIT`. Each used to have a connection of its own: three handshakes and three sign-ins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drain_sends_every_message_on_one_connection() {
    let seen: Shared = Arc::new(Mutex::new(Transcript::default()));
    let port = serve(seen.clone()).await;
    let mut it = three_queued(port).await;
    let cancel = CancellationToken::new();

    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(report.submitted, 3, "{report:?}");
    assert_eq!(report.still_queued, 0, "{report:?}");

    let seen = seen.lock().unwrap();
    assert_eq!(seen.connections, 1, "{:?}", seen.commands);
    assert_eq!(heard(&seen, "EHLO"), 1, "{:?}", seen.commands);
    assert_eq!(heard(&seen, "AUTH"), 1, "{:?}", seen.commands);
    assert_eq!(heard(&seen, "MAIL FROM"), 3, "{:?}", seen.commands);
    assert_eq!(accepted(&seen), ["first", "second", "third"]);
    assert_eq!(
        seen.commands.last().map(String::as_str),
        Some("QUIT"),
        "the drain did not end the session: {:?}",
        seen.commands
    );
}

/// A server that closes the connection partway through a drain, as one that caps the messages
/// on a session does, costs one more connection: the drain signs in again and goes on, and no
/// message the server already accepted is sent twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_closed_mid_drain_is_opened_again_and_nothing_is_sent_twice() {
    let seen: Shared = Arc::new(Mutex::new(Transcript {
        per_connection: Some(2),
        ..Transcript::default()
    }));
    let port = serve(seen.clone()).await;
    let mut it = three_queued(port).await;
    let cancel = CancellationToken::new();

    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(report.submitted, 3, "{report:?}");
    assert_eq!(report.outbox_settled, 3, "{report:?}");
    assert!(report.needs_attention.is_empty(), "{report:?}");

    let seen = seen.lock().unwrap();
    assert_eq!(seen.connections, 2, "{:?}", seen.commands);
    assert_eq!(heard(&seen, "AUTH"), 2, "{:?}", seen.commands);
    assert_eq!(accepted(&seen), ["first", "second", "third"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submission_that_cannot_connect_is_retried_not_lost() {
    // Port 1 on loopback refuses. A send that failed must stay queued: the user pressed send,
    // and a message that vanishes because the laptop was on a train is the worst outcome here.
    let mut it = compose(1).await;
    let cancel = CancellationToken::new();

    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(report.submitted, 0);
    assert_eq!(report.outbox_settled, 0, "nothing was settled");
    // And the pass says so. A refused connection is a retry rather than trouble, so it never
    // reaches `needs_attention` — which meant someone who ran `send` and then `sync` read
    // "0 sent" and had no reason to think their mail was still sitting here.
    assert_eq!(
        report.still_queued, 1,
        "a message that did not go must be counted as still waiting"
    );

    let still_queued = in_read!(it.store, |reader| mail_store::outbox::due(
        &mut reader,
        &acct_account(),
        now() + jiff::SignedDuration::from_hours(1)
    )
    .await
    .unwrap());
    assert_eq!(still_queued.len(), 1, "the submission was dropped");

    match state_of(&it.store, it.draft.id).await {
        SendState::Failed { retry, .. } => assert!(
            !matches!(retry, Retry::Fatal),
            "a refused connection must not be fatal: {retry:?}"
        ),
        other => panic!("expected Failed with a retry, got {other:?}"),
    }
}

/// A POP3 server holding one message, `held`, for as long as the test runs: enough of RFC 1939
/// for a sync, and nothing it does could take away mail this client keeps for itself.
async fn serve_pop(held: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let held = held.clone();
            tokio::spawn(async move {
                let (read, mut write) = sock.into_split();
                let mut lines = BufReader::new(read).lines();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = write.write_all(b"+OK POP3 ready\r\n").await;
                while let Ok(Some(line)) = lines.next_line().await {
                    let upper = line.trim_end().to_ascii_uppercase();
                    let verb = upper.split_whitespace().next().unwrap_or("").to_owned();
                    let reply = match verb.as_str() {
                        "CAPA" => "+OK\r\nTOP\r\nUIDL\r\nUSER\r\nSASL PLAIN\r\n.\r\n".to_owned(),
                        "AUTH" | "USER" | "PASS" => "+OK\r\n".to_owned(),
                        "STAT" => format!("+OK 1 {}\r\n", held.len()),
                        "UIDL" => "+OK\r\n1 ask-0001\r\n.\r\n".to_owned(),
                        "LIST" => format!("+OK\r\n1 {}\r\n.\r\n", held.len()),
                        "TOP" => {
                            let head = held.split("\r\n\r\n").next().unwrap_or("");
                            format!("+OK\r\n{head}\r\n\r\n.\r\n")
                        }
                        "RETR" => format!("+OK\r\n{held}.\r\n"),
                        "QUIT" => {
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "the fake server's client may have hung up first"
                            )]
                            let _ = write.write_all(b"+OK bye\r\n").await;
                            return;
                        }
                        _ => "-ERR unknown command\r\n".to_owned(),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pop3_send_is_kept_in_sent_on_its_conversation_and_outlives_the_next_sync() {
    // POP3 has no Sent folder. A client that keeps no copy of what it sends leaves the user with
    // none anywhere: the server accepted it and nobody can read it back.
    let seen: Shared = Arc::new(Mutex::new(Transcript::default()));
    let smtp = serve(seen.clone()).await;
    let pop = serve_pop(
        "From: Bea <bea@example.test>\r\n\
         To: me@example.test\r\n\
         Subject: lunch on friday?\r\n\
         Date: Tue, 14 Nov 2023 21:00:00 +0000\r\n\
         Message-ID: <ask@example.test>\r\n\
         \r\n\
         Are you free?\r\n"
            .to_owned(),
    )
    .await;
    let mut it = open(smtp, pop, None).await;
    let cancel = CancellationToken::new();

    pop3_sync(&mut it.engine).await;
    let in_inbox = in_role(&it.store, MailboxRole::Inbox).await;
    assert_eq!(in_inbox, 1, "precondition: her message arrived");
    let asked = in_read!(it.store, |reader| mail_store::message::by_rfc_id(
        &mut reader,
        &acct_account(),
        &mail_domain::RfcMessageId::parse("ask@example.test").unwrap(),
    )
    .await
    .unwrap())
    .expect("her message is stored");
    let parent = held(&it.store, asked).await;

    // The answer.
    let answer = Draft {
        in_reply_to: Some(parent.id),
        ..it.draft.clone()
    };
    queue(&it.store, &answer, Some(&parent)).await;
    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(report.submitted, 1, "{report:?}");
    assert!(
        report.needs_attention.is_empty(),
        "{:?}",
        report.needs_attention
    );

    let SendState::Sent {
        message: Some(copy),
        ..
    } = state_of(&it.store, answer.id).await
    else {
        panic!("a POP3 send must point at the copy it kept");
    };
    let kept = held(&it.store, copy).await;
    assert_eq!(kept.mailbox, MailboxRole::Sent);
    assert_eq!(kept.read, ReadState::Read, "the user wrote it");
    assert_eq!(kept.thread, parent.thread, "the answer joins her question");
    assert_eq!(kept.from.unwrap().email, "me@example.test");
    // The copy is the message that went, byte for byte, as the server was handed it, plus the
    // `Bcc` that the transmitted bytes leave out (RFC 5322 §3.6.3).
    let Body::Present { raw, .. } = kept.body else {
        panic!("the copy holds its body: {:?}", kept.body);
    };
    let bytes = in_read!(it.store, |reader| mail_store::blob::get(&mut reader, &raw)
        .await
        .unwrap()
        .expect("the raw message is stored"));
    let bytes = String::from_utf8(bytes).unwrap();
    assert!(
        bytes.contains("Bcc: uma@example.test\r\n"),
        "the sender's copy names who was blind-copied:\n{bytes}"
    );
    assert_eq!(
        bytes.replace("Bcc: uma@example.test\r\n", ""),
        seen.lock().unwrap().body,
        "the kept copy differs from what was submitted"
    );
    assert!(
        !seen.lock().unwrap().body.to_lowercase().contains("bcc:"),
        "the transmitted message never carries the Bcc"
    );
    let in_sent = in_role(&it.store, MailboxRole::Sent).await;
    assert_eq!(in_sent, 1, "the Sent place lists it");

    // The next sync knows nothing of it, and must not take it away.
    pop3_sync(&mut it.engine).await;
    let after = held(&it.store, copy).await;
    assert_eq!(after.mailbox, MailboxRole::Sent);
    assert_eq!(after.thread, parent.thread);
    assert_eq!(in_role(&it.store, MailboxRole::Sent).await, 1);
}

/// What a drain of three queued messages, against a server that answers `verb` with `reply`
/// instead of its own, did to the first of them and to the rest.
struct Refused {
    report: mail_core::runtime::SyncReport,
    states: Vec<(String, SendState)>,
    waiting: Vec<String>,
    accepted: Vec<String>,
    commands: Vec<String>,
}

async fn refused_at(verb: &'static str, reply: &'static str) -> Refused {
    let seen: Shared = Arc::new(Mutex::new(Transcript {
        refuse: Some((verb, reply)),
        ..Transcript::default()
    }));
    let port = serve(seen.clone()).await;
    let mut it = three_queued(port).await;
    let cancel = CancellationToken::new();
    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    let mut states: Vec<(String, SendState)> = in_read!(it.store, |reader| read::drafts(
        &mut reader,
        &acct_account()
    )
    .await
    .unwrap())
    .into_iter()
    .map(|d| (d.subject, d.state))
    .collect();
    states.sort_by_key(|(subject, _)| {
        ["first", "second", "third"]
            .iter()
            .position(|s| s == subject)
    });
    let due = in_read!(it.store, |reader| mail_store::outbox::due(
        &mut reader,
        &acct_account(),
        now() + jiff::SignedDuration::from_hours(24 * 365)
    )
    .await
    .unwrap());
    let mut waiting = Vec::new();
    for entry in due {
        if let ProtoOp::Submit { draft, .. } = entry.op {
            // A submission whose draft is gone has no subject to name; it is left out.
            let found = in_read!(it.store, |reader| read::draft(&mut reader, draft)
                .await
                .unwrap());
            waiting.extend(found.map(|d| d.subject));
        }
    }
    let seen = seen.lock().unwrap();
    Refused {
        report,
        states,
        waiting,
        accepted: accepted(&seen),
        commands: seen.commands.clone(),
    }
}

/// A submission the server will not take now: the row waits and goes again, the draft says it
/// is retrying, nothing is said to the person, and nothing behind it overtakes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submission_told_to_wait_stays_queued_and_holds_back_what_follows() {
    let it = refused_at("MAIL FROM", "451 4.3.0 Try again later").await;
    assert_eq!(it.report.submitted, 0);
    assert_eq!(it.report.outbox_settled, 0);
    assert!(it.report.needs_attention.is_empty(), "{:?}", it.report);
    assert!(!it.report.verdict.reauth);
    assert_eq!(
        it.report.verdict.hold, None,
        "a wait a send asked for is the row's, not the pass's"
    );
    assert!(it.accepted.is_empty());
    assert_eq!(it.waiting, ["first", "second", "third"], "no row is lost");
    assert_eq!(it.report.still_queued, 3);
    match &it.states[0].1 {
        SendState::Failed { retry, .. } => {
            assert!(!matches!(retry, Retry::Fatal), "{retry:?}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        it.states[1].1,
        SendState::Queued,
        "the next did not overtake"
    );
    assert_eq!(it.states[2].1, SendState::Queued);
    assert_eq!(
        it.commands
            .iter()
            .filter(|c| c.starts_with("MAIL FROM"))
            .count(),
        1,
        "{:?}",
        it.commands
    );
}

/// A submission the server refuses for good: the row is dropped, the draft says why, the person
/// is told, and what follows waits for the next drain rather than racing ahead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submission_refused_for_good_is_dropped_with_its_reason_and_stops_the_drain() {
    let it = refused_at("MAIL FROM", "550 5.7.1 Sender refused").await;
    assert_eq!(it.report.submitted, 0);
    assert_eq!(it.report.outbox_settled, 0);
    assert_eq!(it.report.needs_attention.len(), 1, "{:?}", it.report);
    assert!(it.report.needs_attention[0].contains("Sender refused"));
    assert!(!it.report.verdict.reauth);
    assert_eq!(it.waiting, ["second", "third"]);
    assert_eq!(it.report.still_queued, 2);
    match &it.states[0].1 {
        SendState::Failed { retry, reason } => {
            assert!(matches!(retry, Retry::Fatal), "{retry:?}");
            assert!(reason.contains("Sender refused"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(it.states[1].1, SendState::Queued);
    assert_eq!(it.states[2].1, SendState::Queued);
    assert!(it.accepted.is_empty());
}

/// A sending credential the server refuses is the row's trouble and the draft's, not the
/// account's: the row waits, the pass is not told to ask the person to sign in, and nothing is
/// said as a note.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_sending_password_is_the_rows_and_not_the_passes() {
    let it = refused_at("AUTH", "535 5.7.8 Authentication credentials invalid").await;
    assert_eq!(it.report.submitted, 0);
    assert!(!it.report.verdict.reauth, "sending is apart from receiving");
    assert!(it.report.needs_attention.is_empty(), "{:?}", it.report);
    assert_eq!(it.waiting, ["first", "second", "third"], "no row is lost");
    assert!(
        matches!(
            &it.states[0].1,
            SendState::Failed {
                retry: Retry::NeedsReauth,
                ..
            }
        ),
        "{:?}",
        it.states
    );
    assert!(it.accepted.is_empty());
}

/// Gives the account's password, and once a server refuses it, another: one the server takes
/// where `welcome`, and refuses like the first where not.
struct Renewing {
    seen: Shared,
    welcome: bool,
}

type Given<'a, T> =
    std::pin::Pin<Box<dyn Future<Output = Result<T, mail_auth::CredentialError>> + Send + 'a>>;

impl TokenSource for Renewing {
    fn ahead<'a>(&'a self, _: Token) -> Given<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn after_refusal<'a>(&'a self, _: Token) -> Given<'a, AfterRefusal> {
        Box::pin(async {
            if self.welcome {
                self.seen.lock().unwrap().refuse = None;
            }
            Ok(AfterRefusal::TryAgain)
        })
    }

    fn current<'a>(&'a self, _: Token) -> Given<'a, Credential> {
        Box::pin(async { Ok(Credential::Password(SecretText::new(PASSWORD.to_owned()))) })
    }
}

/// One message through a server that refuses the first credential it is given.
async fn renewed(welcome: bool) -> (mail_core::runtime::SyncReport, Vec<String>, usize) {
    let seen: Shared = Arc::new(Mutex::new(Transcript {
        refuse: Some(("AUTH", "535 5.7.8 Authentication credentials invalid")),
        ..Transcript::default()
    }));
    let port = serve(seen.clone()).await;
    let tokens = Arc::new(Renewing {
        seen: seen.clone(),
        welcome,
    });
    let mut it = open(port, 1, Some(tokens)).await;
    queue(&it.store, &it.draft, None).await;
    let cancel = CancellationToken::new();
    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    let seen = seen.lock().unwrap();
    let sign_ins = seen.commands.iter().filter(|c| c.starts_with("AUTH"));
    (report, seen.bodies.clone(), sign_ins.count())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_sending_token_is_renewed_and_the_message_goes_once() {
    let (report, bodies, sign_ins) = renewed(true).await;
    assert_eq!(report.submitted, 1, "{report:?}");
    assert_eq!(bodies.len(), 1);
    assert_eq!(sign_ins, 2);
}

/// Signing in again would mint the same token, so nobody is asked to, and the message is kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sending_token_refused_after_renewal_is_not_renewed_again() {
    let (report, bodies, sign_ins) = renewed(false).await;
    assert_eq!(
        (report.submitted, report.still_queued),
        (0, 1),
        "{report:?}"
    );
    assert!(!report.verdict.reauth);
    assert!(
        report
            .needs_attention
            .iter()
            .any(|n| n.contains("signing in again would not help")),
        "{report:?}"
    );
    assert!(bodies.is_empty());
    assert_eq!(sign_ins, 2);
}

/// The window and a `mailo sync` in a terminal, emptying one outbox at the same moment.
#[tokio::test]
async fn two_that_empty_one_outbox_send_each_message_once_and_in_order() {
    let seen: Shared = Arc::default();
    let port = serve(seen.clone()).await;
    let mut it = compose(port).await;
    for subject in ["second", "third"] {
        let next = Draft {
            subject: subject.to_owned(),
            ..draft()
        };
        queue(&it.store, &next, None).await;
    }
    let mut other = engine_on(&it.store, plan(port, 1), None);
    let cancel = CancellationToken::new();
    let (one, two) = tokio::join!(
        it.engine.drain_outbox(&cancel, now()),
        other.drain_outbox(&cancel, now())
    );
    assert_eq!(one.unwrap().still_queued, 0);
    assert_eq!(two.unwrap().still_queued, 0);
    let seen = seen.lock().unwrap();
    let subjects: Vec<&str> = seen
        .bodies
        .iter()
        .filter_map(|body| body.lines().find_map(|line| line.strip_prefix("Subject: ")))
        .collect();
    assert_eq!(subjects, ["lunch on friday", "second", "third"]);
}

/// Every queued message as it stands when mailo is killed while the server has it.
async fn begun(store: &Store) {
    let ids = in_read!(store, |reader| mail_store::outbox::due(
        &mut reader,
        &acct_account(),
        now()
    )
    .await
    .unwrap());
    assert!(!ids.is_empty());
    for entry in ids {
        in_write!(store, |write| mail_store::outbox::set_begun(
            &mut write, entry.id, true
        )
        .await
        .unwrap());
    }
}

/// The drafts still queued to be sent, however far off they are due.
async fn still_queued(store: &Store) -> usize {
    in_read!(store, |reader| mail_store::outbox::due(
        &mut reader,
        &acct_account(),
        now() + jiff::SignedDuration::from_hours(24 * 365)
    )
    .await
    .unwrap())
    .len()
}

/// Whether `state` says that the message may have been sent, and that it waits for the person.
fn may_have_been_sent(state: &SendState) -> bool {
    matches!(state, SendState::Failed { reason, retry: Retry::Unanswered } if reason.contains("may have been sent"))
}

/// A server that takes a message and hangs up before it answers may have delivered it. It is not
/// sent again, on the kept connection's replacement or later: its draft says so instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_whose_answer_is_lost_is_not_sent_again() {
    let seen: Shared = Arc::new(Mutex::new(Transcript {
        hangs_up_on: Some(2),
        ..Transcript::default()
    }));
    let port = serve(seen.clone()).await;
    let mut it = three_queued(port).await;
    let cancel = CancellationToken::new();

    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(report.submitted, 1, "{report:?}");
    assert!(!report.needs_attention.is_empty(), "{report:?}");
    assert_eq!(accepted(&seen.lock().unwrap()), ["first", "second"]);

    let later = now() + jiff::SignedDuration::from_hours(24);
    let report = it.engine.drain_outbox(&cancel, later).await.unwrap();
    assert_eq!(report.submitted, 1, "{report:?}");
    assert_eq!(
        accepted(&seen.lock().unwrap()),
        ["first", "second", "third"]
    );
    assert_eq!(still_queued(&it.store).await, 0);
    let second = {
        let mut read = it.store.read().await.unwrap();
        mail_store::draft::list(&mut read, &it.draft.account)
            .await
            .unwrap()
            .into_iter()
            .find(|held| held.subject == "second")
            .expect("the draft the server never answered for")
    };
    assert!(may_have_been_sent(&second.state), "{:?}", second.state);
}

/// Quitting while the server is deciding waits for its answer, so a message it took is a sent one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_after_the_message_is_handed_over_waits_for_the_answer() {
    let cancel = CancellationToken::new();
    let seen: Shared = Arc::new(Mutex::new(Transcript {
        stopped_at: Some((".", cancel.clone())),
        ..Transcript::default()
    }));
    let port = serve(seen.clone()).await;
    let mut it = compose(port).await;

    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert!(cancel.is_cancelled());
    assert_eq!(report.submitted, 1, "{report:?}");
    assert_eq!(seen.lock().unwrap().bodies.len(), 1);
    assert!(matches!(
        state_of(&it.store, it.draft.id).await,
        SendState::Sent { .. }
    ));
    assert_eq!(still_queued(&it.store).await, 0);
}

/// Quitting before the message is handed over sends nothing and loses nothing: it is still queued,
/// and the next run sends it, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_the_message_is_handed_over_leaves_it_queued() {
    for verb in ["EHLO", "MAIL FROM", "RCPT TO", "DATA"] {
        let cancel = CancellationToken::new();
        let seen: Shared = Arc::new(Mutex::new(Transcript {
            stopped_at: Some((verb, cancel.clone())),
            ..Transcript::default()
        }));
        let port = serve(seen.clone()).await;
        let mut it = compose(port).await;

        let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
        assert!(cancel.is_cancelled(), "{verb}");
        assert_eq!(report.submitted, 0, "{verb}: {report:?}");
        assert!(report.needs_attention.is_empty(), "{verb}: {report:?}");
        assert_eq!(state_of(&it.store, it.draft.id).await, SendState::Queued);
        assert_eq!(still_queued(&it.store).await, 1, "{verb}");

        let again = CancellationToken::new();
        let report = it.engine.drain_outbox(&again, now()).await.unwrap();
        assert_eq!(report.submitted, 1, "{verb}: {report:?}");
        assert_eq!(seen.lock().unwrap().bodies.len(), 1, "{verb}");
    }
}

/// A message that was on its way when mailo was killed may have been sent. The next run does not
/// send it again, and its draft does not stay on its way for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_on_its_way_when_mailo_was_killed_is_the_persons_to_decide() {
    let seen: Shared = Arc::default();
    let port = serve(seen.clone()).await;
    let mut it = compose(port).await;
    begun(&it.store).await;

    let report = it
        .engine
        .drain_outbox(&CancellationToken::new(), now())
        .await
        .unwrap();
    assert_eq!(report.submitted, 0, "{report:?}");
    assert!(seen.lock().unwrap().bodies.is_empty());
    let state = state_of(&it.store, it.draft.id).await;
    assert!(may_have_been_sent(&state), "{state:?}");
    assert_eq!(still_queued(&it.store).await, 0);
}

/// A redirect or a receipt has no draft to say what became of it. It is not sent twice either, and
/// what is kept of what did not happen says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_with_no_draft_is_not_sent_again_and_is_said() {
    let seen: Shared = Arc::default();
    let port = serve(seen.clone()).await;
    let mut it = open(port, 1, None).await;
    let post = posting(&it.draft, &identity(), None, &[]).expect("the draft has recipients");
    let mut write = it.store.write().await.unwrap();
    submission(&mut write, DraftId::generate(), &post).await;
    write.commit().await.unwrap();
    begun(&it.store).await;

    let report = it
        .engine
        .drain_outbox(&CancellationToken::new(), now())
        .await
        .unwrap();
    assert_eq!(report.submitted, 0, "{report:?}");
    assert!(seen.lock().unwrap().bodies.is_empty());
    assert_eq!(still_queued(&it.store).await, 0);
    let said = in_read!(it.store, |reader| mail_store::not_done::list(&mut reader)
        .await
        .unwrap());
    assert_eq!(said.len(), 1);
    assert!(said[0].why.contains("may have been sent"), "{said:?}");
}
