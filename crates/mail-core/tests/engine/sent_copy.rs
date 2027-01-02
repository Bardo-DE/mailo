//! The copy of what an IMAP account sends: SMTP files nothing (RFC 6409), so unless the server
//! is Gmail or Microsoft's the client uploads the message to the `\Sent` mailbox itself
//! (RFC 3501 §6.3.11, RFC 6154), flagged `\Seen`, with the blind recipients named in it
//! (RFC 5322 §3.6.3) and never anywhere on the wire to the other recipients.
//!
//! Both servers are on real sockets and record what they were told. The POP3 pairings are in
//! `submission_end_to_end.rs` (SMTP) and `graph_send.rs` (Graph).

use crate::fixture::now;
use mail_auth::Credential;
use mail_auth::SecretText;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::ImapEngine;
use mail_core::{Store, read};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::mime::posting;
use mail_domain::*;
use mail_proto::backend::{Authenticate, ImapBackend};
use mail_proto::{ImapAuth, ImapCommand, ImapSession};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000c1"))
}
const IDENTITY: IdentityId =
    IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000c2"));
const PASSWORD: &str = "s3cr3t";

/// What the submission server was told.
#[derive(Debug, Default)]
struct Smtp {
    commands: Vec<String>,
    body: String,
}

type SmtpSeen = Arc<Mutex<Smtp>>;

async fn serve_smtp(seen: SmtpSeen) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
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
                let _ = write.write_all(b"220 smtp.example ESMTP ready\r\n").await;
                let mut in_data = false;
                let mut body = String::new();
                while let Ok(Some(line)) = lines.next_line().await {
                    if in_data {
                        if line == "." {
                            in_data = false;
                            seen.lock().unwrap().body = std::mem::take(&mut body);
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "the fake server's client may have hung up first"
                            )]
                            let _ = write.write_all(b"250 2.0.0 Ok: queued\r\n").await;
                        } else {
                            body.push_str(line.strip_prefix('.').unwrap_or(&line));
                            body.push_str("\r\n");
                        }
                        continue;
                    }
                    let upper = line.to_uppercase();
                    if !upper.starts_with("AUTH ") {
                        seen.lock().unwrap().commands.push(line.clone());
                    }
                    let reply = if upper.starts_with("EHLO") {
                        "250-smtp.example\r\n250-8BITMIME\r\n250 AUTH PLAIN\r\n"
                    } else if upper.starts_with("AUTH") {
                        "235 2.7.0 Accepted\r\n"
                    } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
                        "250 2.1.0 Ok\r\n"
                    } else if upper.starts_with("DATA") {
                        in_data = true;
                        "354 End data with <CR><LF>.<CR><LF>\r\n"
                    } else if upper.starts_with("QUIT") {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "the fake server's client may have hung up first"
                        )]
                        let _ = write.write_all(b"221 2.0.0 Bye\r\n").await;
                        return;
                    } else {
                        "500 5.5.2 Unrecognized command\r\n"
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

/// What the IMAP server was asked to store: the `APPEND` line and the literal behind it.
type Stored = Arc<Mutex<Vec<(String, String)>>>;

/// An IMAP server that takes `APPEND`s. With `drop_first`, the first one is answered by
/// closing the connection, which is a network that went away mid-upload.
async fn serve_imap(stored: Stored, drop_first: bool) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let appends = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let (stored, appends) = (stored.clone(), appends.clone());
            tokio::spawn(async move {
                if sock
                    .write_all(b"* OK [CAPABILITY IMAP4rev1 UIDPLUS] ready\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                let mut buf = Vec::new();
                loop {
                    let mut chunk = [0u8; 4096];
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                    while let Some(at) = buf.windows(2).position(|w| w == b"\r\n") {
                        let line = String::from_utf8_lossy(&buf[..at]).to_string();
                        buf.drain(..at + 2);
                        let (tag, rest) = line.split_once(' ').unwrap_or((&line, ""));
                        let upper = rest.to_uppercase();
                        let reply = if upper.starts_with("CAPABILITY") {
                            format!("* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK done\r\n")
                        } else if upper.starts_with("APPEND") {
                            if drop_first && appends.fetch_add(1, Ordering::SeqCst) == 0 {
                                return;
                            }
                            let want: usize = rest
                                .rsplit_once('{')
                                .and_then(|(_, n)| n.trim_end_matches('}').parse().ok())
                                .unwrap_or(0);
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "the fake server's client may have hung up first"
                            )]
                            let _ = sock.write_all(b"+ ready for literal\r\n").await;
                            while buf.len() < want + 2 {
                                let mut chunk = [0u8; 4096];
                                match sock.read(&mut chunk).await {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                                }
                            }
                            let body = buf.drain(..want).collect::<Vec<u8>>();
                            buf.drain(..2);
                            stored.lock().unwrap().push((
                                rest.to_owned(),
                                String::from_utf8_lossy(&body).to_string(),
                            ));
                            format!("{tag} OK [APPENDUID 42 7] done\r\n")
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
                            format!("{tag} OK done\r\n")
                        };
                        if sock.write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                }
            });
        }
    });
    port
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

fn draft() -> Draft {
    let to = |email: &str| Address {
        name: None,
        email: email.parse().unwrap(),
    };
    Draft {
        id: DraftId::generate(),
        account: acct_account(),
        identity: IDENTITY,
        to: vec![to("bea@example.test")],
        cc: vec![to("cara@example.test")],
        bcc: vec![to("uma@example.test")],
        subject: "lunch on friday".to_owned(),
        in_reply_to: None,
        forward_of: None,
        text: "Shall we say one o'clock?\r\n".to_owned(),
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
    engine: ImapEngine,
    draft: Draft,
    _dir: tempfile::TempDir,
}

/// An IMAP account sending through the SMTP server at `smtp`, with its draft queued. The server
/// has a Sent mailbox where `sent_folder` is true, as a `SPECIAL-USE` listing would have said.
async fn compose(smtp: u16, imap: u16, sent_folder: bool) -> Sending {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
    in_write!(store, |write| mail_store::account::insert_identity(
        &mut write,
        &identity()
    )
    .await
    .unwrap());
    let secrets = mail_auth::Vault::in_memory();
    secrets
        .blocking_set(
            &mail_auth::Entry::new(&acct_account(), mail_auth::Slot::IncomingPassword),
            &Credential::Password(SecretText::new(PASSWORD.to_owned())),
        )
        .unwrap();

    let draft = draft();
    let post = posting(&draft, &identity(), None, &[]).expect("the draft has recipients");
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
            mail_from: post.mail_from.clone(),
            rcpt_to: post.rcpt_to.clone(),
            delivery: mail_domain::DeliveryReport::Unrequested,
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
    mail_store::draft::set_state(&mut write, draft.id, &SendState::Queued, now())
        .await
        .unwrap();
    write.commit().await.unwrap();

    let caps = AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles(if sent_folder {
            vec![("Sent".to_owned(), MailboxRole::Sent)]
        } else {
            Vec::new()
        }),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: now(),
    };
    let auth = ImapAuth {
        username: "me@example.test".to_owned(),
        credential: mail_proto::Credential::password(PASSWORD.to_owned()),
        sasl: vec![SaslMech::Plain],
    };
    let backend = ImapBackend::new(
        acct_account(),
        caps,
        Box::new(move |authenticate, commands: Vec<ImapCommand>| {
            let mut all = Vec::new();
            if authenticate == Authenticate::First {
                all.push(ImapCommand::Login);
            }
            all.extend(commands);
            ImapSession::new(auth.clone(), all)
        }),
    );
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: imap,
            tls: Tls::Plaintext,
        }),
        // A loopback server that is no Gmail, so nothing files the copy but this client.
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: smtp,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: vec![identity()],
    };
    let engine = ImapEngine::new(
        acct_account(),
        plan,
        backend,
        store.clone(),
        secrets.clone(),
    );
    Sending {
        store,
        engine,
        draft,
        _dir: dir,
    }
}

/// Where the draft `id` is in its sending.
async fn sent_state(store: &Store, id: DraftId) -> SendState {
    in_read!(store, |reader| read::draft(&mut reader, id)
        .await
        .unwrap()
        .unwrap()
        .state)
}

fn mail_from_count(seen: &SmtpSeen) -> usize {
    seen.lock()
        .unwrap()
        .commands
        .iter()
        .filter(|c| c.to_uppercase().starts_with("MAIL FROM"))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_imap_send_on_a_server_that_files_nothing_uploads_a_seen_copy_to_sent_with_the_bcc() {
    let smtp: SmtpSeen = Arc::default();
    let stored: Stored = Arc::default();
    let mut it = compose(
        serve_smtp(smtp.clone()).await,
        serve_imap(stored.clone(), false).await,
        true,
    )
    .await;
    let cancel = CancellationToken::new();

    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(report.submitted, 1, "{report:?}");
    assert_eq!(
        report.appended, 1,
        "the copy went in the same pass: {report:?}"
    );
    assert!(report.needs_attention.is_empty(), "{report:?}");
    assert_eq!(report.still_queued, 0, "{report:?}");

    let stored = std::mem::take(&mut *stored.lock().unwrap());
    assert_eq!(stored.len(), 1, "exactly one copy is filed: {stored:?}");
    let (line, literal) = &stored[0];
    assert!(line.contains("Sent"), "the \\Sent mailbox: {line}");
    assert!(line.contains("(\\Seen)"), "the user wrote it: {line}");
    assert!(
        literal.contains("Bcc: uma@example.test\r\n"),
        "the sender's copy records who was blind-copied:\n{literal}"
    );
    assert!(literal.contains("Subject: lunch on friday"), "{literal}");

    // The wire never had it: the blind recipient is in the envelope and nowhere else.
    let smtp = std::mem::take(&mut *smtp.lock().unwrap());
    assert!(
        smtp.commands
            .iter()
            .any(|c| c == "RCPT TO:<uma@example.test>"),
        "{:?}",
        smtp.commands
    );
    let wire = smtp.body.to_lowercase();
    assert!(!wire.contains("bcc:") && !wire.contains("uma@"), "{wire}");
    assert_eq!(
        literal.replace("Bcc: uma@example.test\r\n", ""),
        smtp.body,
        "the copy is the message that went"
    );

    match sent_state(&it.store, it.draft.id).await {
        SendState::Sent { message, .. } => {
            assert_eq!(message, None, "a sync finds the uploaded copy in Sent")
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_that_could_not_be_uploaded_waits_in_the_outbox_and_is_never_sent_twice() {
    let smtp: SmtpSeen = Arc::default();
    let stored: Stored = Arc::default();
    let mut it = compose(
        serve_smtp(smtp.clone()).await,
        serve_imap(stored.clone(), true).await,
        true,
    )
    .await;
    let cancel = CancellationToken::new();

    let first = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(first.submitted, 1, "the message went: {first:?}");
    assert!(stored.lock().unwrap().is_empty(), "the connection was cut");
    assert_eq!(first.still_queued, 1, "the copy is waiting: {first:?}");

    // Later, with the network back.
    let later = now() + jiff::SignedDuration::from_hours(1);
    let second = it.engine.drain_outbox(&cancel, later).await.unwrap();
    assert_eq!(second.appended, 1, "{second:?}");
    assert_eq!(second.submitted, 0, "{second:?}");
    assert_eq!(stored.lock().unwrap().len(), 1);
    assert_eq!(mail_from_count(&smtp), 1, "the message was submitted once");
    assert!(in_read!(it.store, |reader| mail_store::outbox::due(
        &mut reader,
        &acct_account(),
        later
    )
    .await
    .unwrap()
    .is_empty()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_imap_account_whose_server_names_no_sent_mailbox_keeps_its_copy_here() {
    // Uploading to a path nobody confirmed is how a message lands where no one looks.
    let smtp: SmtpSeen = Arc::default();
    let stored: Stored = Arc::default();
    let mut it = compose(
        serve_smtp(smtp.clone()).await,
        serve_imap(stored.clone(), false).await,
        false,
    )
    .await;
    let cancel = CancellationToken::new();

    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(report.submitted, 1, "{report:?}");
    assert!(stored.lock().unwrap().is_empty(), "nothing was guessed");
    let SendState::Sent {
        message: Some(copy),
        ..
    } = sent_state(&it.store, it.draft.id).await
    else {
        panic!("the copy is kept here");
    };
    let kept = in_read!(it.store, |reader| read::message(&mut reader, copy)
        .await
        .unwrap()
        .expect("the copy is held"));
    assert_eq!(kept.mailbox, MailboxRole::Sent);
    let Body::Present { raw, .. } = kept.body else {
        panic!("{:?}", kept.body);
    };
    let bytes = in_read!(it.store, |reader| mail_store::blob::get(&mut reader, &raw)
        .await
        .unwrap()
        .expect("the raw message is stored"));
    assert!(
        String::from_utf8(bytes)
            .unwrap()
            .contains("Bcc: uma@example.test\r\n")
    );
}

/// Puts a message here for the draft of `it` to answer, and makes the draft its reply.
async fn answering(it: &Sending) -> MessageId {
    let parent = Message {
        account: acct_account(),
        body: Body::Absent,
        ..mail_domain::testing::message(1, "bea@example.test", "lunch", "")
    };
    let id = parent.id;
    let draft = Draft {
        in_reply_to: Some(id),
        state: SendState::Queued,
        ..it.draft.clone()
    };
    in_write!(it.store, |write| mail_core::write::apply(
        &mut write,
        &acct_account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![
                Change::MessageUpsert(Box::new(parent)),
                Change::DraftUpsert(Box::new(draft)),
            ],
        },
        now(),
    )
    .await
    .unwrap());
    id
}

async fn marks_of(store: &Store, id: MessageId) -> ReplyMarks {
    in_read!(store, |reader| read::message(&mut reader, id)
        .await
        .unwrap()
        .expect("the parent is held")
        .marks)
}

/// The message a reply answers is marked once the server has taken the reply, and not for one
/// taken back before it left or one that never got there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_reply_the_server_accepted_marks_what_it_answers() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Case {
        Accepted,
        Undone,
        Failed,
    }
    for case in [Case::Accepted, Case::Undone, Case::Failed] {
        let smtp = match case {
            Case::Accepted | Case::Undone => serve_smtp(SmtpSeen::default()).await,
            // A port nothing listens on any more.
            Case::Failed => TcpListener::bind("127.0.0.1:0")
                .await
                .unwrap()
                .local_addr()
                .unwrap()
                .port(),
        };
        let imap = serve_imap(Stored::default(), false).await;
        let mut it = compose(smtp, imap, false).await;
        let parent = answering(&it).await;
        assert!(
            marks_of(&it.store, parent).await.is_empty(),
            "queued: {case:?}"
        );
        if case == Case::Undone {
            in_write!(it.store, |write| mail_core::compose::unsend(
                &mut write,
                it.draft.id,
                now()
            )
            .await
            .unwrap());
        }

        let cancel = CancellationToken::new();
        let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();

        assert_eq!(
            report.submitted,
            usize::from(case == Case::Accepted),
            "{case:?}: {report:?}"
        );
        let marks = marks_of(&it.store, parent).await;
        assert_eq!(
            marks.contains(ReplyMark::Replied),
            case == Case::Accepted,
            "{case:?}: {marks:?}"
        );
    }
}

/// The row of an accepted send, what its draft says of it and the copy of what went are one
/// write: a process that ends between them would leave the copy nowhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_copy_of_an_accepted_send_is_queued_with_the_end_of_its_row_or_not_at_all() {
    let smtp: SmtpSeen = Arc::default();
    let stored: Stored = Arc::default();
    let mut it = compose(
        serve_smtp(smtp.clone()).await,
        serve_imap(stored.clone(), false).await,
        true,
    )
    .await;
    mail_store::testing::refuse_draft_ends(&it.store).await;
    let cancel = CancellationToken::new();

    it.engine
        .drain_outbox(&cancel, now())
        .await
        .expect_err("the end of the send cannot be written");

    let queued = mail_store::testing::outbox_ops(&it.store, &acct_account()).await;
    assert!(
        matches!(queued.as_slice(), [ProtoOp::Submit { .. }]),
        "{queued:?}"
    );
}
