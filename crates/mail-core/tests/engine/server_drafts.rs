//! A draft's copy in the server's Drafts folder, over real sockets: kept as it changes, one copy
//! at a time, and gone once the draft is sent.
//!
//! The IMAP server holds a Drafts folder for real: `APPEND` puts a message in it under a new UID,
//! `UID SEARCH` and `UID FETCH` read the messages it holds, `UID STORE` sets their flags and
//! `UID EXPUNGE` removes the `\Deleted` ones it names. So a copy left behind, or one removed that
//! should not have been, shows in what the folder holds afterwards, whatever the client said.
//! Two clients on one server are two devices.

use crate::fixture::{IDENTITY, acct_account, now};
use mail_auth::{Credential, SecretText};
use mail_core::Store;
use mail_core::fixtures::{in_write, seed};
use mail_core::runtime::ImapEngine;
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
pub(crate) struct Held {
    pub uid: u32,
    pub flags: Vec<String>,
    pub body: String,
}

/// The Drafts folder, and every command the server was sent.
#[derive(Debug, Default)]
pub(crate) struct Folder {
    pub held: Vec<Held>,
    pub next_uid: u32,
    pub commands: Vec<String>,
    /// The next upload is kept, and the connection dropped before it is answered.
    pub lose_answer: bool,
    /// What was moved to Trash and not yet expunged.
    pub trash: Vec<Held>,
    /// Offers `MOVE`, as Gmail does.
    pub moves: bool,
}

pub(crate) type Shared = Arc<Mutex<Folder>>;

impl Folder {
    /// The messages not marked `\Deleted`: what another client shows.
    pub(crate) fn live(&self) -> Vec<Held> {
        self.held
            .iter()
            .filter(|held| !held.flags.iter().any(|f| f == "\\Deleted"))
            .cloned()
            .collect()
    }
}

impl Held {
    /// The `Message-ID` line, as a header fetch gives it.
    fn id_header(&self) -> String {
        let line = self
            .body
            .lines()
            .find(|line| line.to_ascii_lowercase().starts_with("message-id:"));
        // No such header: the blank line alone.
        line.map_or_else(|| "\r\n".to_owned(), |line| format!("{line}\r\n\r\n"))
    }
}

/// The answer to `UID SEARCH <criteria>`, for the criteria this client sends.
fn search(folder: &Folder, criteria: &str) -> String {
    let upper = criteria.to_uppercase();
    let id = criteria
        .split_once('"')
        .and_then(|(_, after)| after.rsplit_once('"'))
        .map(|(id, _)| id.to_owned());
    let uid: Option<u32> = upper
        .strip_prefix("UID ")
        .and_then(|rest| rest.split(' ').next())
        // A set that is not a number names no UID.
        .and_then(|uid| uid.parse().ok());
    let found: Vec<String> = folder
        .held
        .iter()
        .filter(|held| {
            // DRAFT matches the \Draft flag (RFC 9051 §6.4.4.1).
            (held.flags.iter().any(|f| f == "\\Draft")
                || !upper.split(' ').any(|key| key == "DRAFT"))
                && !(upper.starts_with("UNDELETED") && held.flags.iter().any(|f| f == "\\Deleted"))
                && id
                    .as_ref()
                    .is_none_or(|id| held.body.contains(&format!("Message-ID: {id}\r\n")))
                && uid.is_none_or(|uid| held.uid == uid)
        })
        .map(|held| held.uid.to_string())
        .collect();
    format!("* SEARCH {}\r\n", found.join(" "))
}

/// The answer to `UID FETCH <set> <items>`: each message whole, or its `Message-ID` alone.
fn fetch(folder: &Folder, set: &str, items: &str) -> String {
    let uids = uids_of(set);
    folder
        .held
        .iter()
        .enumerate()
        .filter(|(_, held)| uids.contains(&held.uid))
        .map(|(at, held)| {
            let (section, text) = if items.to_uppercase().contains("HEADER.FIELDS") {
                ("BODY[HEADER.FIELDS (MESSAGE-ID)]", held.id_header())
            } else {
                ("BODY[]", held.body.clone())
            };
            format!(
                "* {} FETCH (UID {} {section} {{{}}}\r\n{text})\r\n",
                at + 1,
                held.uid,
                text.len()
            )
        })
        .collect()
}

/// The UIDs a set like `3,5` names.
fn uids_of(set: &str) -> Vec<u32> {
    // A piece that is not a number names no UID.
    set.split(',').filter_map(|n| n.parse().ok()).collect()
}

/// An IMAP server with a Drafts folder. `uidplus` decides whether it offers `UID EXPUNGE`.
pub(crate) async fn serve_imap(folder: Shared, uidplus: bool) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let caps = match (uidplus, folder.lock().unwrap().moves) {
        (true, true) => "IMAP4rev1 UIDPLUS MOVE UNSELECT",
        (true, false) => "IMAP4rev1 UIDPLUS UNSELECT",
        (false, true) => "IMAP4rev1 MOVE UNSELECT",
        (false, false) => "IMAP4rev1 UNSELECT",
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
                // Whether the mailbox selected on this connection is the Trash.
                let mut trashed = false;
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
                            trashed = upper.contains("TRASH");
                            let folder = folder.lock().unwrap();
                            format!(
                                "* {} EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n\
                                 * OK [UIDNEXT {}] next\r\n{tag} OK [READ-WRITE] done\r\n",
                                folder.held.len(),
                                folder.next_uid.max(1)
                            )
                        } else if upper.starts_with("UID SEARCH ") {
                            let found =
                                search(&folder.lock().unwrap(), &rest["UID SEARCH ".len()..]);
                            format!("{found}{tag} OK done\r\n")
                        } else if upper.starts_with("UID FETCH ") {
                            let asked = &rest["UID FETCH ".len()..];
                            let (set, items) = asked.split_once(' ').unwrap_or((asked, ""));
                            let found = fetch(&folder.lock().unwrap(), set, items);
                            format!("{found}{tag} OK done\r\n")
                        } else if let Some(asked) = upper.strip_prefix("UID MOVE ") {
                            let (set, _) = asked.split_once(' ').unwrap_or((asked, ""));
                            let uids = uids_of(set);
                            let mut folder = folder.lock().unwrap();
                            let (mut moved, kept): (Vec<Held>, Vec<Held>) =
                                std::mem::take(&mut folder.held)
                                    .into_iter()
                                    .partition(|held| uids.contains(&held.uid));
                            folder.held = kept;
                            let mut copied = String::new();
                            for held in &mut moved {
                                let from = held.uid;
                                held.uid = folder.next_uid;
                                folder.next_uid += 1;
                                copied = format!("* OK [COPYUID 7 {from} {}] moved\r\n", held.uid);
                            }
                            folder.trash.append(&mut moved);
                            format!("{copied}{tag} OK done\r\n")
                        } else if let Some(store) = upper.strip_prefix("UID STORE ") {
                            let (set, what) = store.split_once(' ').unwrap_or((store, ""));
                            assert_eq!(what, "+FLAGS.SILENT (\\DELETED)", "{rest}");
                            let uids = uids_of(set);
                            let mut folder = folder.lock().unwrap();
                            let selected = if trashed {
                                &mut folder.trash
                            } else {
                                &mut folder.held
                            };
                            for held in selected.iter_mut() {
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
                                let mut folder = folder.lock().unwrap();
                                let selected = if trashed {
                                    &mut folder.trash
                                } else {
                                    &mut folder.held
                                };
                                selected.retain(|held| {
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
                            if std::mem::take(&mut folder.lose_answer) {
                                return;
                            }
                            // Without UIDPLUS, no `APPENDUID`: the new copy is searched for.
                            if uidplus {
                                format!("{tag} OK [APPENDUID 7 {uid}] append done\r\n")
                            } else {
                                format!("{tag} OK append done\r\n")
                            }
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
pub(crate) async fn serve_smtp(sent: Arc<Mutex<usize>>) -> u16 {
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

pub(crate) fn identity() -> Identity {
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

pub(crate) fn draft() -> Draft {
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
        original: None,
        automatic: false,
        state: SendState::Editing,
        updated: now(),
    }
}

pub(crate) struct Writing {
    pub store: Arc<Store>,
    pub engine: ImapEngine,
    pub draft: Draft,
    _dir: tempfile::TempDir,
}

impl Writing {
    /// The store, the engine and the directory the store is in.
    pub(crate) fn into_parts(self) -> (Arc<Store>, ImapEngine, tempfile::TempDir) {
        (self.store, self.engine, self._dir)
    }
}

/// An IMAP account on the server at `imap`, sending through `smtp`, whose server names a Drafts
/// folder, with a draft being written.
async fn writing(imap: u16, smtp: u16) -> Writing {
    let it = device(imap, smtp).await;
    save(&it.store, &it.draft).await;
    it
}

/// [`writing`] with nothing written yet: another device on the same account. Its `draft` is not
/// stored.
pub(crate) async fn device(imap: u16, smtp: u16) -> Writing {
    device_of(imap, smtp, |caps| caps).await
}

/// [`device`], with what its server is believed to support changed by `of`.
async fn device_of(imap: u16, smtp: u16, of: fn(AccountCaps) -> AccountCaps) -> Writing {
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
    let caps = of(caps);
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
    let engine = ImapEngine::new(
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

pub(crate) async fn save(store: &Store, draft: &Draft) {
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

pub(crate) fn drafts() -> MailboxRef {
    MailboxRef {
        account: acct_account(),
        path: "Drafts".to_owned(),
    }
}

/// Queue `draft` to be sent, as Send does.
pub(crate) async fn queue_send(store: &Store, draft: &Draft) {
    let post = posting(draft, &identity(), None, &[]).unwrap();
    let mut write = store.write().await.unwrap();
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
    mail_store::draft::set_state(&mut write, draft.id, &SendState::Queued, now())
        .await
        .unwrap();
    write.commit().await.unwrap();
}

/// Queue the draft's copy as it now stands, as the composer's autosave does.
pub(crate) async fn keep(store: &Store, draft: &Draft) {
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

    queue_send(&it.store, &edited).await;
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
    let edited = Draft {
        text: "and more\r\n".to_owned(),
        ..it.draft.clone()
    };
    save(&it.store, &edited).await;
    keep(&it.store, &edited).await;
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

/// The drafts `store` holds, by their text.
pub(crate) async fn texts(store: &Store) -> Vec<(DraftId, String)> {
    let mut read = store.read().await.unwrap();
    let mut drafts: Vec<(DraftId, String)> = mail_core::read::drafts(&mut read, &acct_account())
        .await
        .unwrap()
        .into_iter()
        .map(|draft| (draft.id, draft.text.trim().to_owned()))
        .collect();
    drafts.sort_by(|a, b| a.1.cmp(&b.1));
    drafts
}

pub(crate) fn words(drafts: &[(DraftId, String)]) -> Vec<&str> {
    drafts.iter().map(|(_, text)| text.as_str()).collect()
}

/// One pass over drafts: the folder read, then the outbox.
pub(crate) async fn pass(it: &mut Writing, later: i64) {
    let cancel = CancellationToken::new();
    let at = now() + jiff::SignedDuration::from_secs(later);
    it.engine.sync_drafts(&cancel, at).await.unwrap();
    let report = it.engine.drain_outbox(&cancel, at).await.unwrap();
    assert!(report.needs_attention.is_empty(), "{report:?}");
}

/// Change the words of the draft `id` as the composer saves them, and ask for its copy.
pub(crate) async fn write_on(store: &Store, id: DraftId, text: &str) {
    let mut read = store.read().await.unwrap();
    let held = mail_core::read::draft(&mut read, id)
        .await
        .unwrap()
        .expect("the draft is here");
    drop(read);
    let edited = Draft {
        text: format!("{text}\r\n"),
        ..held
    };
    save(store, &edited).await;
    keep(store, &edited).await;
}

pub(crate) fn uploads(folder: &Shared) -> usize {
    let folder = folder.lock().unwrap();
    folder
        .commands
        .iter()
        .filter(|c| c.starts_with("APPEND"))
        .count()
}

/// Two devices, one holding the draft written on `ada`, brought to `bea`.
pub(crate) async fn passed_on(folder: &Shared) -> (Writing, Writing, DraftId) {
    let imap = serve_imap(folder.clone(), true).await;
    let smtp = serve_smtp(Arc::default()).await;
    let mut ada = writing(imap, smtp).await;
    let mut bea = device(imap, smtp).await;
    keep(&ada.store, &ada.draft).await;
    pass(&mut ada, 0).await;
    pass(&mut bea, 0).await;
    let there = texts(&bea.store).await;
    assert_eq!(words(&there), ["to be continued"]);
    let id = there[0].0;
    (ada, bea, id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_goes_back_and_forth_between_two_devices_and_one_copy_stands() {
    let folder: Shared = Arc::default();
    let (mut ada, mut bea, id) = passed_on(&folder).await;

    // Looked at and left as it is: nothing goes up.
    let mut read = bea.store.read().await.unwrap();
    let held = mail_core::read::draft(&mut read, id)
        .await
        .unwrap()
        .unwrap();
    drop(read);
    assert_eq!(held.bcc, ada.draft.bcc);
    keep(&bea.store, &held).await;
    pass(&mut bea, 1).await;
    assert_eq!(uploads(&folder), 1);

    write_on(&bea.store, id, "finished by bea").await;
    pass(&mut bea, 2).await;
    pass(&mut ada, 2).await;
    assert_eq!(words(&texts(&ada.store).await), ["finished by bea"]);
    assert_eq!(folder.lock().unwrap().held.len(), 1);

    let back = texts(&ada.store).await[0].0;
    write_on(&ada.store, back, "and again by ada").await;
    pass(&mut ada, 3).await;
    pass(&mut bea, 3).await;
    assert_eq!(words(&texts(&bea.store).await), ["and again by ada"]);
    assert_eq!(folder.lock().unwrap().held.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_changed_on_both_devices_becomes_two_and_loses_no_word() {
    let folder: Shared = Arc::default();
    let (mut ada, mut bea, id) = passed_on(&folder).await;

    write_on(&bea.store, id, "what bea wrote").await;
    pass(&mut bea, 1).await;
    let edited = Draft {
        text: "what ada wrote\r\n".to_owned(),
        ..ada.draft.clone()
    };
    save(&ada.store, &edited).await;
    pass(&mut ada, 2).await;
    assert_eq!(
        words(&texts(&ada.store).await),
        ["what ada wrote", "what bea wrote"]
    );

    pass(&mut bea, 3).await;
    assert_eq!(
        words(&texts(&bea.store).await),
        ["what ada wrote", "what bea wrote"]
    );
    assert_eq!(folder.lock().unwrap().held.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_discarded_on_one_device_leaves_both_and_does_not_return() {
    let folder: Shared = Arc::default();
    let (mut ada, mut bea, id) = passed_on(&folder).await;

    let mut write = bea.store.write().await.unwrap();
    mail_core::compose::discard(&mut write, id).await.unwrap();
    write.commit().await.unwrap();
    pass(&mut bea, 1).await;
    pass(&mut bea, 2).await;
    assert!(texts(&bea.store).await.is_empty());
    assert!(folder.lock().unwrap().held.is_empty());

    pass(&mut ada, 3).await;
    assert!(texts(&ada.store).await.is_empty());
    assert_eq!(uploads(&folder), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_whose_answer_is_lost_does_not_leave_two_copies() {
    let folder: Shared = Arc::default();
    let mut it = writing(
        serve_imap(folder.clone(), true).await,
        serve_smtp(Arc::default()).await,
    )
    .await;
    folder.lock().unwrap().lose_answer = true;
    keep(&it.store, &it.draft).await;
    it.engine
        .drain_outbox(&CancellationToken::new(), now())
        .await
        .unwrap();
    assert_eq!(folder.lock().unwrap().held.len(), 1);

    // Long past the retry's wait.
    pass(&mut it, 86_400).await;
    assert_eq!(folder.lock().unwrap().held.len(), 1);
    assert_eq!(uploads(&folder), 1);
    assert_eq!(words(&texts(&it.store).await), ["to be continued"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_sent_from_one_device_disappears_from_the_other() {
    let folder: Shared = Arc::default();
    let (mut ada, mut bea, id) = passed_on(&folder).await;

    let mut read = bea.store.read().await.unwrap();
    let held = mail_core::read::draft(&mut read, id)
        .await
        .unwrap()
        .unwrap();
    drop(read);
    queue_send(&bea.store, &held).await;
    pass(&mut bea, 1).await;
    assert!(folder.lock().unwrap().held.is_empty());

    pass(&mut ada, 2).await;
    assert!(texts(&ada.store).await.is_empty());
    assert_eq!(uploads(&folder), 1);
}

/// Gmail as it is believed to be: mailboxes are labels, there is `MOVE`, and the server names a
/// Trash.
fn gmail(caps: AccountCaps) -> AccountCaps {
    AccountCaps {
        archive: ArchiveMeans::DropInbox,
        move_ext: MoveExt::Supported,
        folders: FolderRoles(vec![
            ("Drafts".to_owned(), MailboxRole::Drafts),
            ("Trash".to_owned(), MailboxRole::Trash),
        ]),
        ..caps
    }
}

/// A device on a Gmail server.
async fn on_gmail(folder: &Shared, uidplus: bool) -> Writing {
    folder.lock().unwrap().moves = true;
    let imap = serve_imap(folder.clone(), uidplus).await;
    let smtp = serve_smtp(Arc::default()).await;
    let it = device_of(imap, smtp, gmail).await;
    save(&it.store, &it.draft).await;
    it
}

async fn discard(store: &Store, id: DraftId) {
    let mut write = store.write().await.unwrap();
    mail_core::compose::discard(&mut write, id).await.unwrap();
    write.commit().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gmail_moves_an_old_copy_of_its_own_to_trash_and_destroys_it_there() {
    let folder: Shared = Arc::default();
    let mut it = on_gmail(&folder, true).await;
    keep(&it.store, &it.draft).await;
    pass(&mut it, 0).await;
    write_on(&it.store, it.draft.id, "finished").await;
    pass(&mut it, 1).await;
    {
        let folder = folder.lock().unwrap();
        assert_eq!(folder.held.len(), 1, "{:?}", folder.commands);
        assert!(folder.held[0].body.contains("finished"));
        assert!(folder.trash.is_empty(), "{:?}", folder.commands);
        assert!(folder.commands.iter().any(|c| c.starts_with("UID MOVE 1 ")));
    }

    discard(&it.store, it.draft.id).await;
    pass(&mut it, 2).await;
    let folder = folder.lock().unwrap();
    assert!(folder.held.is_empty(), "{:?}", folder.commands);
    assert!(folder.trash.is_empty(), "{:?}", folder.commands);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gmail_moves_a_copy_another_client_wrote_to_trash_and_leaves_it_there() {
    let folder: Shared = Arc::default();
    let mut it = on_gmail(&folder, true).await;
    discard(&it.store, it.draft.id).await;
    folder.lock().unwrap().held.push(Held {
        uid: 40,
        flags: vec!["\\Draft".to_owned()],
        body: "From: Me <me@example.test>\r\nTo: bea@example.test\r\nSubject: elsewhere\r\n\
               Message-ID: <else@example.test>\r\n\r\nfrom the phone\r\n"
            .to_owned(),
    });
    folder.lock().unwrap().next_uid = 41;
    pass(&mut it, 0).await;
    let there = texts(&it.store).await;
    assert_eq!(words(&there), ["from the phone"]);

    discard(&it.store, there[0].0).await;
    pass(&mut it, 1).await;
    pass(&mut it, 2).await;
    assert!(texts(&it.store).await.is_empty());
    let folder = folder.lock().unwrap();
    assert!(folder.held.is_empty(), "{:?}", folder.commands);
    assert_eq!(folder.trash.len(), 1, "{:?}", folder.commands);
    assert!(folder.trash[0].body.contains("from the phone"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_left_there_for_saying_no_sender_is_read_again_and_taken() {
    let folder: Shared = Arc::default();
    let mut it = on_gmail(&folder, true).await;
    discard(&it.store, it.draft.id).await;
    folder.lock().unwrap().held.push(Held {
        uid: 40,
        flags: vec!["\\Draft".to_owned()],
        body: "To: bea@example.test\r\nSubject: unsent\r\n\r\nno sender yet\r\n".to_owned(),
    });
    folder.lock().unwrap().next_uid = 41;
    // As it was left when only a draft that names its sender was taken.
    let copy = RemoteRef::Imap {
        mailbox: "Drafts".to_owned(),
        uidvalidity: 7,
        uid: 40,
    };
    let then = seed::Waits::Identities(BlobHash::of(b"me@example.test\n"));
    seed::left_on_the_server(&it.store, &acct_account(), &[copy], &then).await;

    pass(&mut it, 0).await;
    assert_eq!(words(&texts(&it.store).await), ["no sender yet"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_begun_in_gmail_and_changed_here_leaves_one_copy() {
    let folder: Shared = Arc::default();
    let mut it = on_gmail(&folder, true).await;
    discard(&it.store, it.draft.id).await;
    folder.lock().unwrap().held.push(Held {
        uid: 40,
        flags: vec!["\\Draft".to_owned()],
        body: "From: Me <me@example.test>\r\nTo: bea@example.test\r\nSubject: elsewhere\r\n\
               Message-ID: <else@example.test>\r\n\r\nfrom the phone\r\n"
            .to_owned(),
    });
    folder.lock().unwrap().next_uid = 41;
    pass(&mut it, 0).await;
    let there = texts(&it.store).await;
    write_on(&it.store, there[0].0, "finished").await;
    pass(&mut it, 1).await;
    pass(&mut it, 2).await;
    assert_eq!(words(&texts(&it.store).await), ["finished"]);
    let folder = folder.lock().unwrap();
    assert_eq!(folder.held.len(), 1, "{:?}", folder.commands);
    assert!(folder.held[0].body.contains("finished"));
    assert_eq!(folder.trash.len(), 1, "{:?}", folder.commands);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gmail_is_sent_nothing_without_uidplus() {
    let folder: Shared = Arc::default();
    let mut it = on_gmail(&folder, false).await;
    keep(&it.store, &it.draft).await;
    pass(&mut it, 0).await;
    assert_eq!(uploads(&folder), 0);
    assert_eq!(words(&texts(&it.store).await), ["to be continued"]);
}

/// Gmail's site puts a draft changed there in the folder as another message, under an id of its
/// own and without the `\Draft` flag, and the copy it was made from goes.
#[tokio::test]
async fn a_draft_changed_on_gmail_s_site_is_changed_here() {
    for message_id in ["<of-gmail-s-own@mail.gmail.com>", ""] {
        let folder: Shared = Arc::default();
        let mut it = on_gmail(&folder, true).await;
        keep(&it.store, &it.draft).await;
        pass(&mut it, 0).await;
        {
            let mut folder = folder.lock().unwrap();
            let ours = folder.held.pop().expect("the copy went up");
            let id = match message_id {
                "" => ours.id_header().trim_end().to_owned(),
                own => format!("Message-ID: {own}"),
            };
            let uid = folder.next_uid;
            folder.next_uid += 1;
            folder.held.push(Held {
                uid,
                flags: vec!["\\Seen".to_owned()],
                body: format!(
                    "MIME-Version: 1.0\r\nDate: Sun, 27 Dec 2026 05:22:00 +0800\r\n{id}\r\n\
                     Subject: Draft Test\r\nFrom: Me <me@example.test>\r\n\
                     Content-Type: multipart/alternative; boundary=\"00000000000012ab\"\r\n\r\n\
                     --00000000000012ab\r\nContent-Type: text/plain; charset=\"UTF-8\"\r\n\r\n\
                     draft\r\n\r\nand more\r\n\r\n\
                     --00000000000012ab\r\nContent-Type: text/html; charset=\"UTF-8\"\r\n\r\n\
                     <div dir=\"ltr\"><p>draft</p><div>and more</div></div>\r\n\r\n\
                     --00000000000012ab--\r\n"
                ),
            });
        }
        pass(&mut it, 1).await;
        pass(&mut it, 2).await;
        let there = texts(&it.store).await;
        assert_eq!(there.len(), 1, "{there:?}");
        assert!(
            there[0].1.contains("draft") && there[0].1.contains("and more"),
            "{there:?}"
        );
        // And changed here again, one copy is left there.
        write_on(&it.store, there[0].0, "finished").await;
        pass(&mut it, 3).await;
        pass(&mut it, 4).await;
        assert_eq!(words(&texts(&it.store).await), ["finished"]);
        let folder = folder.lock().unwrap();
        assert_eq!(folder.held.len(), 1, "{:?}", folder.commands);
        assert!(folder.held[0].body.contains("finished"));
    }
}

/// A draft kept here whose copy is gone from the server, with copies there it was not told of:
/// one of them may be what became of it, so it goes only once each of them is here.
#[tokio::test]
async fn a_draft_is_not_thrown_away_beside_a_copy_that_is_not_here() {
    let elsewhere = |uid: u32, html: &str| Held {
        uid,
        flags: vec![],
        body: format!(
            "From: Me <me@example.test>\r\nSubject: elsewhere\r\n\
             Message-ID: <else-{uid}@example.test>\r\n\
             Content-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n"
        ),
    };
    // (how many are there, what they say, whether the draft is still here after each pass)
    let unread = "<p>more</p>";
    let refused = "<p><font color=\"red\">more</font></p>";
    for (count, html, kept) in [
        (1, refused, [true, true]),
        (25, refused, [true, true]),
        // More than one pass reads.
        (25, unread, [true, false]),
        (1, unread, [false, false]),
    ] {
        let folder: Shared = Arc::default();
        let mut it = on_gmail(&folder, true).await;
        keep(&it.store, &it.draft).await;
        pass(&mut it, 0).await;
        {
            let mut folder = folder.lock().unwrap();
            folder.held = (100..100 + count).map(|uid| elsewhere(uid, html)).collect();
            folder.next_uid = 1000;
        }
        for (at, kept) in (1..).zip(kept) {
            pass(&mut it, at).await;
            let here = texts(&it.store).await;
            let still = here.iter().any(|(id, _)| *id == it.draft.id);
            assert_eq!(still, kept, "{count} of {html}, pass {at}: {here:?}");
        }
    }
}

/// The copy that cannot be opened is seen while the draft's own is still there, which goes later.
#[tokio::test]
async fn a_draft_is_kept_when_its_copy_goes_after_one_that_could_not_be_opened_came() {
    let folder: Shared = Arc::default();
    let mut it = on_gmail(&folder, true).await;
    keep(&it.store, &it.draft).await;
    pass(&mut it, 0).await;
    let ours = {
        let mut folder = folder.lock().unwrap();
        let ours = folder.held[0].uid;
        folder.held.push(Held {
            uid: 100,
            flags: vec![],
            body: "From: Me <me@example.test>\r\nSubject: elsewhere\r\n\
                   Message-ID: <else@example.test>\r\n\
                   Content-Type: text/html; charset=utf-8\r\n\r\n\
                   <p><font color=\"red\">more</font></p>\r\n"
                .to_owned(),
        });
        folder.next_uid = 1000;
        ours
    };
    pass(&mut it, 1).await;
    // Its own is saved again there first, as it was and at another address.
    for held in &mut folder.lock().unwrap().held {
        if held.uid == ours {
            held.uid = 101;
            held.body = held
                .body
                .replacen("Subject:", "X-Saved: again\r\nSubject:", 1);
        }
    }
    pass(&mut it, 2).await;
    folder.lock().unwrap().held.retain(|held| held.uid != 101);
    pass(&mut it, 3).await;
    pass(&mut it, 4).await;
    let here = texts(&it.store).await;
    assert_eq!(here.len(), 1, "{here:?}");
    assert_eq!(here[0].0, it.draft.id);
}
