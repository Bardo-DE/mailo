//! A draft's copy in the server's Drafts folder, over real sockets: kept as it changes, one copy
//! at a time, and gone once the draft is sent.
//!
//! The IMAP server holds a Drafts folder for real: `APPEND` puts a message in it under a new UID,
//! `UID SEARCH DRAFT HEADER Message-ID` reads the messages it holds, `UID STORE` sets their flags
//! and `UID EXPUNGE` removes the `\Deleted` ones it names. So a copy left behind, or one removed that
//! should not have been, shows in what the folder holds afterwards, whatever the client said.

use crate::fixture::{IDENTITY, acct_account, now};
use mail_core::Store;
use mail_core::engine::AccountEngine;
use mail_core::fixtures::{in_write, seed};
use mail_core::secrets::{Credential, SecretText};
use mail_domain::mime::posting;
use mail_domain::*;
use mail_proto::backend::{Authenticate, ImapBackend};
use mail_proto::{ImapAuth, ImapCommand, ImapSession};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const PASSWORD: &str = "s3cr3t";

/// One message in the server's Drafts folder.
#[derive(Debug, Clone)]
struct Held {
    uid: u32,
    flags: Vec<String>,
    body: String,
}

/// The Drafts folder, and every command the server was sent.
#[derive(Debug, Default)]
struct Folder {
    held: Vec<Held>,
    next_uid: u32,
    commands: Vec<String>,
}

type Shared = Arc<Mutex<Folder>>;

impl Folder {
    /// The messages not marked `\Deleted`: what another client shows.
    fn live(&self) -> Vec<Held> {
        self.held
            .iter()
            .filter(|held| !held.flags.iter().any(|f| f == "\\Deleted"))
            .cloned()
            .collect()
    }
}

/// The UIDs a set like `3,5` names.
fn uids_of(set: &str) -> Vec<u32> {
    // A piece that is not a number names no UID.
    set.split(',').filter_map(|n| n.parse().ok()).collect()
}

/// An IMAP server with a Drafts folder. `uidplus` decides whether it offers `UID EXPUNGE`.
async fn serve_imap(folder: Shared, uidplus: bool) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let caps = if uidplus {
        "IMAP4rev1 UIDPLUS UNSELECT"
    } else {
        "IMAP4rev1 UNSELECT"
    };
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let folder = folder.clone();
            tokio::spawn(async move {
                let greeting = format!("* OK [CAPABILITY {caps}] ready\r\n");
                if sock.write_all(greeting.as_bytes()).await.is_err() {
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
                        if !upper.starts_with("LOGIN") {
                            folder.lock().unwrap().commands.push(rest.to_owned());
                        }
                        let reply = if upper.starts_with("CAPABILITY") {
                            format!("* CAPABILITY {caps}\r\n{tag} OK done\r\n")
                        } else if upper.starts_with("LIST") {
                            format!(
                                "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
                                 * LIST (\\HasNoChildren \\Drafts) \"/\" \"Drafts\"\r\n\
                                 {tag} OK done\r\n"
                            )
                        } else if upper.starts_with("LSUB") {
                            format!("* LSUB () \"/\" \"INBOX\"\r\n{tag} OK done\r\n")
                        } else if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
                            let folder = folder.lock().unwrap();
                            format!(
                                "* {} EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n\
                                 * OK [UIDNEXT {}] next\r\n{tag} OK [READ-WRITE] done\r\n",
                                folder.held.len(),
                                folder.next_uid.max(1)
                            )
                        } else if upper.starts_with("UID SEARCH DRAFT HEADER MESSAGE-ID") {
                            let wanted = rest
                                .split_once('"')
                                .and_then(|(_, after)| after.rsplit_once('"'))
                                .map(|(id, _)| id.to_owned())
                                // No quoted id: an empty one, which no copy carries.
                                .unwrap_or_default();
                            let found: Vec<String> = folder
                                .lock()
                                .unwrap()
                                .held
                                .iter()
                                .filter(|held| {
                                    // DRAFT matches the \Draft flag (RFC 9051 §6.4.4.1).
                                    held.flags.contains(&"\\Draft".to_owned())
                                        && held.body.contains(&format!("Message-ID: {wanted}\r\n"))
                                })
                                .map(|held| held.uid.to_string())
                                .collect();
                            format!("* SEARCH {}\r\n{tag} OK done\r\n", found.join(" "))
                        } else if let Some(store) = upper.strip_prefix("UID STORE ") {
                            let (set, what) = store.split_once(' ').unwrap_or((store, ""));
                            assert_eq!(what, "+FLAGS.SILENT (\\DELETED)", "{rest}");
                            let uids = uids_of(set);
                            for held in folder.lock().unwrap().held.iter_mut() {
                                if uids.contains(&held.uid) {
                                    held.flags.push("\\Deleted".to_owned());
                                }
                            }
                            format!("{tag} OK stored\r\n")
                        } else if let Some(set) = upper.strip_prefix("UID EXPUNGE ") {
                            if !uidplus {
                                format!("{tag} BAD no UIDPLUS here\r\n")
                            } else {
                                let uids = uids_of(set);
                                folder.lock().unwrap().held.retain(|held| {
                                    !(uids.contains(&held.uid)
                                        && held.flags.iter().any(|f| f == "\\Deleted"))
                                });
                                format!("{tag} OK expunged\r\n")
                            }
                        } else if upper.starts_with("EXPUNGE") {
                            panic!("a bare EXPUNGE was sent");
                        } else if upper.starts_with("APPEND") {
                            let want: usize = rest
                                .rsplit_once('{')
                                // No literal size: an empty upload.
                                .and_then(|(_, n)| n.trim_end_matches('}').parse().ok())
                                .unwrap_or(0);
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "a client gone mid-upload ends this connection at the next read"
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
                            let flags = rest
                                .split_once('(')
                                .and_then(|(_, after)| after.split_once(')'))
                                .map(|(flags, _)| {
                                    flags.split_whitespace().map(str::to_owned).collect()
                                })
                                // No flag list: the copy is held with none.
                                .unwrap_or_default();
                            let mut folder = folder.lock().unwrap();
                            folder.next_uid = folder.next_uid.max(1);
                            let uid = folder.next_uid;
                            folder.next_uid += 1;
                            folder.held.push(Held {
                                uid,
                                flags,
                                body: String::from_utf8_lossy(&body).to_string(),
                            });
                            // No `APPENDUID`, as UW IMAP: the copies are found by their
                            // Message-ID, never by where an upload said it landed.
                            format!("{tag} OK append done\r\n")
                        } else if upper.starts_with("LOGOUT") {
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "the client may already be gone; the connection ends either way"
                            )]
                            let _ = sock
                                .write_all(format!("* BYE\r\n{tag} OK done\r\n").as_bytes())
                                .await;
                            return;
                        } else if upper.starts_with("LOGIN")
                            || upper.starts_with("NOOP")
                            || upper.starts_with("UNSELECT")
                        {
                            format!("{tag} OK done\r\n")
                        } else {
                            format!("{tag} BAD unknown command\r\n")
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

/// A submission server that accepts every message, and counts them.
async fn serve_smtp(sent: Arc<Mutex<usize>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let sent = sent.clone();
            tokio::spawn(async move {
                let (read, mut write) = sock.into_split();
                let mut lines = BufReader::new(read).lines();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "a client gone before the greeting ends at the first read"
                )]
                let _ = write.write_all(b"220 smtp.example ESMTP ready\r\n").await;
                let mut in_data = false;
                while let Ok(Some(line)) = lines.next_line().await {
                    if in_data {
                        if line == "." {
                            in_data = false;
                            *sent.lock().unwrap() += 1;
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "a client gone after its message ends at the next read"
                            )]
                            let _ = write.write_all(b"250 2.0.0 Ok: queued\r\n").await;
                        }
                        continue;
                    }
                    let upper = line.to_uppercase();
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
                            reason = "the client may already be gone; the connection ends either way"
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
    Draft {
        id: DraftId::generate(),
        account: acct_account(),
        identity: IDENTITY,
        to: vec![Address {
            name: None,
            email: "bea@example.test".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![Address {
            name: None,
            email: "dee@example.test".parse().unwrap(),
        }],
        subject: "half a thought".to_owned(),
        in_reply_to: None,
        forward_of: None,
        text: "to be continued\r\n".to_owned(),
        html: None,
        attachments: vec![],
        receipt: ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        priority: Priority::Normal,
        delivery: DeliveryReport::Unrequested,
        automatic: false,
        state: SendState::Editing,
        updated: now(),
    }
}

struct Writing {
    store: Arc<Store>,
    engine: AccountEngine<ImapBackend>,
    draft: Draft,
    _dir: tempfile::TempDir,
}

/// An IMAP account on the server at `imap`, sending through `smtp`, whose server names a Drafts
/// folder, with a draft being written.
async fn writing(imap: u16, smtp: u16) -> Writing {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
    in_write!(store, |write| mail_store::account::insert_identity(
        &mut write,
        &identity()
    )
    .await
    .unwrap());
    let secrets = mail_core::secrets::Vault::in_memory();
    secrets
        .blocking_set(
            &mail_core::secrets::Entry::new(
                &acct_account(),
                mail_core::secrets::Slot::IncomingPassword,
            ),
            &Credential::Password(SecretText::new(PASSWORD.to_owned())),
        )
        .unwrap();
    let draft = draft();
    save(&store, &draft).await;

    let caps = AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles(vec![("Drafts".to_owned(), MailboxRole::Drafts)]),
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
    let engine = AccountEngine::new(
        acct_account(),
        plan,
        backend,
        store.clone(),
        secrets.clone(),
    );
    Writing {
        store,
        engine,
        draft,
        _dir: dir,
    }
}

async fn save(store: &Store, draft: &Draft) {
    in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &acct_account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftUpsert(Box::new(draft.clone()))],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
}

fn drafts() -> MailboxRef {
    MailboxRef {
        account: acct_account(),
        path: "Drafts".to_owned(),
    }
}

/// Queue the draft's copy as it now stands, as the composer's autosave does.
async fn keep(store: &Store, draft: &Draft) {
    let queued = in_write!(store, |write| {
        mail_core::runtime::server_drafts::queue_keep(&mut write, draft, drafts(), now())
            .await
            .unwrap()
    });
    assert!(queued, "the copy was not queued");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_kept_twice_leaves_one_copy_and_sending_it_removes_that_copy() {
    let folder: Shared = Arc::default();
    let sent = Arc::new(Mutex::new(0));
    let mut it = writing(
        serve_imap(folder.clone(), true).await,
        serve_smtp(sent.clone()).await,
    )
    .await;
    let cancel = CancellationToken::new();
    let message_id = format!("<{}@example.test>", it.draft.id);

    keep(&it.store, &it.draft).await;
    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert!(report.needs_attention.is_empty(), "{report:?}");
    {
        let folder = folder.lock().unwrap();
        assert_eq!(folder.held.len(), 1, "{:?}", folder.commands);
        let copy = &folder.held[0];
        assert!(copy.flags.contains(&"\\Draft".to_owned()), "{copy:?}");
        assert!(copy.flags.contains(&"\\Seen".to_owned()), "{copy:?}");
        assert!(copy.body.contains(&format!("Message-ID: {message_id}\r\n")));
        // Only the sender reads it there, so the blind copy is named.
        assert!(
            copy.body.contains("Bcc: <dee@example.test>\r\n"),
            "{}",
            copy.body
        );
    }
    // Nothing of it is kept here as a message: the draft is the document.
    assert_eq!(
        seed::count(&it.store, seed::Table::Message).await,
        0,
        "the uploaded copy became a message"
    );

    let edited = Draft {
        text: "finished on the train\r\n".to_owned(),
        ..it.draft.clone()
    };
    save(&it.store, &edited).await;
    keep(&it.store, &edited).await;
    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert!(report.needs_attention.is_empty(), "{report:?}");
    {
        let folder = folder.lock().unwrap();
        assert_eq!(
            folder.held.len(),
            1,
            "one copy, the latest: {:?}",
            folder.commands
        );
        assert!(folder.held[0].body.contains("finished on the train"));
        assert!(
            folder
                .commands
                .iter()
                .any(|c| c == "UID STORE 1 +FLAGS.SILENT (\\Deleted)"),
            "{:?}",
            folder.commands
        );
        assert!(
            folder.commands.iter().any(|c| c == "UID EXPUNGE 1"),
            "{:?}",
            folder.commands
        );
    }

    let post = posting(&edited, &identity(), None, &[]).unwrap();
    let mut write = it.store.write().await.unwrap();
    let raw = mail_store::blob::put(&mut write, &post.message)
        .await
        .unwrap();
    mail_core::write::enqueue(
        &mut write,
        &acct_account(),
        RemoteIntent::Send {
            draft: edited.id,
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
    mail_store::draft::set_state(&mut write, edited.id, &SendState::Queued, now())
        .await
        .unwrap();
    write.commit().await.unwrap();
    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(report.submitted, 1, "{report:?}");
    assert!(report.needs_attention.is_empty(), "{report:?}");
    assert_eq!(
        report.still_queued, 0,
        "removed in the same drain: {report:?}"
    );
    assert_eq!(*sent.lock().unwrap(), 1);
    let folder = folder.lock().unwrap();
    assert!(
        folder.held.is_empty(),
        "the sent draft is still in Drafts: {:?}",
        folder.held
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_uidplus_the_old_copy_is_left_marked_deleted_and_nothing_is_expunged() {
    let folder: Shared = Arc::default();
    let mut it = writing(
        serve_imap(folder.clone(), false).await,
        serve_smtp(Arc::default()).await,
    )
    .await;
    let cancel = CancellationToken::new();

    keep(&it.store, &it.draft).await;
    it.engine.drain_outbox(&cancel, now()).await.unwrap();
    keep(&it.store, &it.draft).await;
    let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert!(report.needs_attention.is_empty(), "{report:?}");

    let folder = folder.lock().unwrap();
    assert_eq!(folder.held.len(), 2, "{:?}", folder.commands);
    assert_eq!(folder.live().len(), 1, "one copy shows: {:?}", folder.held);
    assert!(
        !folder
            .commands
            .iter()
            .any(|c| c.to_uppercase().contains("EXPUNGE")),
        "{:?}",
        folder.commands
    );
}
