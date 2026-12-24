//! Operations queued behind a move reach the message where the move put it.
//!
//! Over a real socket, against a server with several mailboxes that really moves messages
//! between them and numbers each arrival with the destination's next UID. A second move queued
//! behind a first used to be sent to the UID the first had moved away from; the server answered
//! OK, because a UID set naming nothing is not an error, and the second move was lost.

use crate::fixture::now;
use jiff::Timestamp;
use mail_core::engine::AccountEngine;
use mail_core::fixtures::{in_read, seed};
use mail_core::secrets::Credential;
use mail_core::secrets::SecretText;
use mail_core::{Store, read};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::dispatch::{PASSES_TO_FIND, SYNCS_TO_FIND};
use mail_proto::backend::{Authenticate, ImapBackend};
use mail_proto::{ImapAuth, ImapCommand, ImapSession};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a2"))
}
const PASSWORD: &str = "s3cr3t";

const RAW: &str = "From: Ada Lovelace <ada@example.test>\r\n\
                   To: me@example.test\r\n\
                   Subject: the engine\r\n\
                   Date: Tue, 14 Nov 2023 22:13:20 +0000\r\n\
                   Message-ID: <engine@example.test>\r\n\
                   \r\n\
                   Notes attached.\r\n";

/// One mailbox on the fake server.
#[derive(Debug, Clone)]
struct Mailbox {
    validity: u32,
    next: u32,
    held: BTreeMap<u32, String>,
    /// The UIDs `\Flagged` is set on.
    flagged: BTreeSet<u32>,
}

impl Mailbox {
    fn empty(validity: u32) -> Self {
        Self {
            validity,
            next: 1,
            held: BTreeMap::new(),
            flagged: BTreeSet::new(),
        }
    }
}

/// Everything the server holds, and every command it was sent.
#[derive(Debug, Default)]
struct Server {
    mailboxes: BTreeMap<String, Mailbox>,
    commands: Vec<String>,
    /// Hang up, once, on the first command starting with the second while the first is
    /// selected, without doing it: a connection lost partway through an operation.
    hang_up: Option<(String, String)>,
    /// Never answer this command in this mailbox.
    silent: Option<(String, String)>,
    /// Refuse for good, with a `NO`, every command starting with the second while the first is
    /// selected, without doing it: a permanent refusal in that mailbox.
    refuse: Vec<(String, String)>,
}

type Shared = Arc<Mutex<Server>>;

/// Whether the server says where a moved message landed: `UIDPLUS`'s `COPYUID`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Uidplus {
    Yes,
    No,
}

async fn serve(uidplus: Uidplus) -> (u16, Shared) {
    let mut inbox = Mailbox::empty(42);
    inbox.held.insert(10, RAW.to_owned());
    inbox.next = 11;
    let server = Server {
        mailboxes: BTreeMap::from([
            ("INBOX".to_owned(), inbox),
            ("Archive".to_owned(), Mailbox::empty(50)),
            ("Trash".to_owned(), Mailbox::empty(60)),
            ("Work".to_owned(), Mailbox::empty(70)),
        ]),
        commands: Vec::new(),
        hang_up: None,
        silent: None,
        refuse: Vec::new(),
    };
    let shared: Shared = Arc::new(Mutex::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = shared.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(session(sock, state.clone(), uidplus));
        }
    });
    (port, shared)
}

/// The quoted mailbox name at the end of a command.
fn quoted(rest: &str) -> String {
    let parts: Vec<&str> = rest.split('"').collect();
    parts
        .get(parts.len().saturating_sub(2))
        .unwrap_or(&"")
        .to_string()
}

/// The UIDs a set names, of those held.
fn named(set: &str, held: &BTreeMap<u32, String>) -> Vec<u32> {
    let mut out = Vec::new();
    for part in set.split(',') {
        match part.split_once(':') {
            Some((a, _)) => {
                let from: u32 = a.parse().unwrap_or(1);
                out.extend(held.keys().filter(|uid| **uid >= from));
            }
            None => out.extend(part.parse::<u32>().ok().filter(|u| held.contains_key(u))),
        }
    }
    out
}

async fn session(mut sock: tokio::net::TcpStream, shared: Shared, uidplus: Uidplus) {
    if sock.write_all(b"* OK ready\r\n").await.is_err() {
        return;
    }
    let mut selected = String::new();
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
            let (tag, rest) = line.split_once(' ').unwrap_or((&line, ""));
            let upper = rest.to_uppercase();
            let (reply, done) = {
                let mut server = shared.lock().unwrap();
                server.commands.push(if upper.starts_with("LOGIN") {
                    "LOGIN".to_owned()
                } else {
                    rest.to_owned()
                });
                if server.hang_up.as_ref().is_some_and(|(mailbox, command)| {
                    *mailbox == selected && upper.starts_with(command)
                }) {
                    server.hang_up = None;
                    return;
                }
                let silent = server.silent.as_ref().is_some_and(|(mailbox, command)| {
                    *mailbox == selected && upper.starts_with(command)
                });
                if silent {
                    continue;
                }
                let refused = server.refuse.iter().any(|(mailbox, command)| {
                    *mailbox == selected && upper.starts_with(command.as_str())
                });
                let reply = if refused {
                    format!("{tag} NO not permitted in this mailbox\r\n")
                } else if upper.starts_with("CAPABILITY") {
                    let plus = if uidplus == Uidplus::Yes {
                        " UIDPLUS"
                    } else {
                        ""
                    };
                    format!("* CAPABILITY IMAP4rev1 MOVE{plus}\r\n{tag} OK done\r\n")
                } else if upper.starts_with("LOGIN") {
                    format!("{tag} OK logged in\r\n")
                } else if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
                    selected = quoted(rest);
                    match server.mailboxes.get(&selected) {
                        Some(mailbox) => format!(
                            "* {} EXISTS\r\n* OK [UIDVALIDITY {}] valid\r\n\
                         * OK [UIDNEXT {}] next\r\n{tag} OK done\r\n",
                            mailbox.held.len(),
                            mailbox.validity,
                            mailbox.next
                        ),
                        None => format!("{tag} NO no such mailbox\r\n"),
                    }
                } else if upper.starts_with("UID FETCH") {
                    let set = rest.split(' ').nth(2).unwrap_or("");
                    let mailbox = &server.mailboxes[&selected];
                    let mut out = String::new();
                    for (seq, uid) in named(set, &mailbox.held).into_iter().enumerate() {
                        let raw = &mailbox.held[&uid];
                        let n = seq + 1;
                        if upper.contains("BODY.PEEK[HEADER]") {
                            let head =
                                raw.split("\r\n\r\n").next().unwrap_or("").to_owned() + "\r\n\r\n";
                            out.push_str(&format!(
                            "* {n} FETCH (UID {uid} FLAGS () BODY[HEADER] {{{}}}\r\n{head})\r\n",
                            head.len()
                        ));
                        } else if upper.contains("BODY.PEEK[]") {
                            out.push_str(&format!(
                                "* {n} FETCH (UID {uid} BODY[] {{{}}}\r\n{raw})\r\n",
                                raw.len()
                            ));
                        } else {
                            out.push_str(&format!(
                                "* {n} FETCH (UID {uid} FLAGS () RFC822.SIZE {})\r\n",
                                raw.len()
                            ));
                        }
                    }
                    out.push_str(&format!("{tag} OK done\r\n"));
                    out
                } else if upper.starts_with("UID MOVE") {
                    let set = rest.split(' ').nth(2).unwrap_or("").to_owned();
                    let target = quoted(rest);
                    let uids = named(&set, &server.mailboxes[&selected].held);
                    let mut from = Vec::new();
                    let mut to = Vec::new();
                    // As a server that takes a `MOVE` into the mailbox it came from literally:
                    // out, and back in under a new UID.
                    for uid in uids {
                        let source = server.mailboxes.get_mut(&selected).unwrap();
                        let raw = source.held.remove(&uid).unwrap();
                        let flagged = source.flagged.remove(&uid);
                        let dest = server.mailboxes.get_mut(&target).unwrap();
                        let new = dest.next;
                        dest.next += 1;
                        dest.held.insert(new, raw);
                        if flagged {
                            dest.flagged.insert(new);
                        }
                        from.push(uid.to_string());
                        to.push(new.to_string());
                    }
                    let validity = server.mailboxes[&target].validity;
                    // RFC 6851 §4.3: `COPYUID` in an untagged OK, before the tagged one.
                    let copyuid = if uidplus == Uidplus::Yes && !from.is_empty() {
                        format!(
                            "* OK [COPYUID {validity} {} {}] moved\r\n",
                            from.join(","),
                            to.join(",")
                        )
                    } else {
                        String::new()
                    };
                    format!("{copyuid}{tag} OK done\r\n")
                } else if upper.starts_with("UID STORE") {
                    let set = rest.split(' ').nth(2).unwrap_or("").to_owned();
                    let mailbox = server.mailboxes.get_mut(&selected).unwrap();
                    let uids = named(&set, &mailbox.held);
                    if upper.contains("+FLAGS (\\FLAGGED)") {
                        mailbox.flagged.extend(uids);
                    } else if upper.contains("-FLAGS (\\FLAGGED)") {
                        for uid in uids {
                            mailbox.flagged.remove(&uid);
                        }
                    }
                    format!("{tag} OK stored\r\n")
                } else if upper.starts_with("LOGOUT") {
                    format!("* BYE\r\n{tag} OK done\r\n")
                } else {
                    format!("{tag} BAD unknown command\r\n")
                };
                (reply, upper.starts_with("LOGOUT"))
            };
            if sock.write_all(reply.as_bytes()).await.is_err() || done {
                return;
            }
        }
    }
}

fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
        folders: FolderRoles(vec![
            ("Archive".to_owned(), MailboxRole::Archive),
            ("Trash".to_owned(), MailboxRole::Trash),
        ]),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Supported,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: now(),
    }
}

struct Fixture {
    store: Arc<Store>,
    engine: AccountEngine<ImapBackend>,
    _dir: tempfile::TempDir,
}

async fn engine(port: u16) -> Fixture {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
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
    let auth = ImapAuth {
        username: "me@example.test".to_owned(),
        credential: mail_proto::Credential::password(PASSWORD.to_owned()),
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
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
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
    let engine = AccountEngine::new(
        acct_account(),
        plan,
        backend,
        store.clone(),
        secrets.clone(),
    );
    Fixture {
        store,
        engine,
        _dir: dir,
    }
}

fn mailbox(path: &str) -> MailboxRef {
    MailboxRef {
        account: acct_account(),
        path: path.to_owned(),
    }
}

/// Every conversation held, newest first.
async fn listed(store: &Store) -> Vec<ThreadSummary> {
    in_read!(store, |reader| read::threads(
        &mut reader,
        &Query {
            filter: Filter::All,
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq {
                after: None,
                limit: 10,
            },
        },
        now()
    )
    .await
    .unwrap()
    .items)
}

/// The messages of the conversation `thread`, oldest first.
async fn members(store: &Store, thread: ThreadId) -> Vec<MessageId> {
    in_read!(store, |reader| read::thread(&mut reader, thread)
        .await
        .unwrap()
        .unwrap()
        .messages)
}

/// The message `id`, as held here.
async fn message_held(store: &Store, id: MessageId) -> Message {
    in_read!(store, |reader| read::message(&mut reader, id)
        .await
        .unwrap()
        .unwrap())
}

/// Where the server holds `message`, as far as this client knows.
async fn addresses(store: &Store, message: MessageId) -> Vec<RemoteRef> {
    in_read!(store, |reader| mail_store::remote::addresses_of(
        &mut reader,
        message
    )
    .await
    .unwrap())
}

/// What is queued for the account and due at [`now`].
async fn due(store: &Store) -> Vec<mail_store::outbox::Entry> {
    in_read!(store, |reader| mail_store::outbox::due(
        &mut reader,
        &acct_account(),
        now()
    )
    .await
    .unwrap())
}

/// Every message held, each with where the server holds it.
async fn held(store: &Store) -> Vec<(MessageId, Vec<RemoteRef>)> {
    let mut held = Vec::new();
    for thread in listed(store).await {
        for id in members(store, thread.id).await {
            held.push((id, addresses(store, id).await));
        }
    }
    held
}

/// The one message, once a sync of the inbox has found it.
async fn the_message(store: &Store) -> MessageId {
    let page = listed(store).await;
    assert_eq!(page.len(), 1, "one message held");
    members(store, page[0].id).await[0]
}

/// Queue `intent` as the window does, with an empty undo.
async fn queue(store: &Store, intent: RemoteIntent) {
    queue_applied(store, intent, Vec::new(), Vec::new()).await;
}

fn file_into(message: MessageId, role: MailboxRole) -> RemoteIntent {
    RemoteIntent::SetMailbox {
        messages: vec![message],
        role,
    }
}

/// What the client asked the server to change, in order: selections and moves and stores.
fn changes(server: &Shared) -> Vec<String> {
    server
        .lock()
        .unwrap()
        .commands
        .iter()
        .filter(|c| {
            let upper = c.to_uppercase();
            upper.starts_with("SELECT")
                || upper.starts_with("UID MOVE")
                || upper.starts_with("UID STORE")
        })
        .cloned()
        .collect()
}

fn holds(server: &Shared, path: &str) -> Vec<u32> {
    server.lock().unwrap().mailboxes[path]
        .held
        .keys()
        .copied()
        .collect()
}

/// The UIDs flagged in `path` on the server.
fn flagged(server: &Shared, path: &str) -> Vec<u32> {
    server.lock().unwrap().mailboxes[path]
        .flagged
        .iter()
        .copied()
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_move_in_the_same_drain_goes_to_the_uid_the_first_was_given() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    it.engine
        .sync(&mailbox("INBOX"), &cancel, now(), 200)
        .await
        .unwrap();
    let message = the_message(&it.store).await;
    server.lock().unwrap().commands.clear();

    // Archived, then — before anything reached the server — trashed.
    queue(&it.store, file_into(message, MailboxRole::Archive)).await;
    queue(&it.store, file_into(message, MailboxRole::Trash)).await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(drained.outbox_settled, 2, "{:?}", drained.needs_attention);
    assert_eq!(drained.still_queued, 0);
    assert_eq!(
        changes(&server),
        vec![
            "SELECT \"INBOX\"".to_owned(),
            "UID MOVE 10 \"Archive\"".to_owned(),
            // Where the first move put it, by the `COPYUID` it was answered with.
            "SELECT \"Archive\"".to_owned(),
            "UID MOVE 1 \"Trash\"".to_owned(),
        ]
    );
    assert_eq!(holds(&server, "Trash"), vec![1], "the second move happened");
    assert!(holds(&server, "Archive").is_empty());
    assert_eq!(
        addresses(&it.store, message).await,
        vec![RemoteRef::Imap {
            mailbox: "Trash".to_owned(),
            uidvalidity: 60,
            uid: 1,
        }]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flag_change_queued_behind_a_move_is_stored_on_the_moved_message() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    it.engine
        .sync(&mailbox("INBOX"), &cancel, now(), 200)
        .await
        .unwrap();
    let message = the_message(&it.store).await;
    server.lock().unwrap().commands.clear();

    queue(&it.store, file_into(message, MailboxRole::Archive)).await;
    queue(
        &it.store,
        RemoteIntent::SetFlags {
            messages: vec![message],
            read: None,
            star: Some(Star::Starred),
        },
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(drained.outbox_settled, 2, "{:?}", drained.needs_attention);
    assert_eq!(
        changes(&server),
        vec![
            "SELECT \"INBOX\"".to_owned(),
            "UID MOVE 10 \"Archive\"".to_owned(),
            "SELECT \"Archive\"".to_owned(),
            "UID STORE 1 +FLAGS (\\Flagged)".to_owned(),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_copyuid_the_second_move_waits_for_the_sync_that_finds_the_message() {
    let (port, server) = serve(Uidplus::No).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    it.engine
        .sync(&mailbox("INBOX"), &cancel, now(), 200)
        .await
        .unwrap();
    let message = the_message(&it.store).await;
    server.lock().unwrap().commands.clear();

    queue(&it.store, file_into(message, MailboxRole::Archive)).await;
    queue(&it.store, file_into(message, MailboxRole::Trash)).await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    // The first went; the second has nowhere to go yet and is not sent to UID 10 in the inbox,
    // which the server would have answered OK and done nothing with.
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert_eq!(drained.still_queued, 1);
    assert!(
        drained.needs_attention.is_empty(),
        "{:?}",
        drained.needs_attention
    );
    assert_eq!(
        changes(&server),
        vec![
            "SELECT \"INBOX\"".to_owned(),
            "UID MOVE 10 \"Archive\"".to_owned(),
        ]
    );
    assert!(addresses(&it.store, message).await.is_empty());
    // Waiting cost it nothing: no attempt counted, no backoff.
    let waiting = due(&it.store)
        .await
        .into_iter()
        .next()
        .expect("still queued");
    assert_eq!(waiting.attempts, 0);

    // The next pass: sync first, as `mailo sync` and a watch do, then drain.
    server.lock().unwrap().commands.clear();
    for path in ["INBOX", "Archive"] {
        it.engine
            .sync(&mailbox(path), &cancel, now(), 200)
            .await
            .unwrap();
    }
    assert_eq!(
        the_message(&it.store).await,
        message,
        "found in Archive as the same message, not a new one"
    );
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert_eq!(drained.still_queued, 0);
    assert_eq!(
        changes(&server),
        vec![
            "SELECT \"Archive\"".to_owned(),
            "UID MOVE 1 \"Trash\"".to_owned(),
        ]
    );
    assert_eq!(holds(&server, "Trash"), vec![1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_made_before_the_sync_finds_where_the_last_one_went_is_sent_after_it() {
    let (port, server) = serve(Uidplus::No).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    it.engine
        .sync(&mailbox("INBOX"), &cancel, now(), 200)
        .await
        .unwrap();
    let message = the_message(&it.store).await;
    queue(&it.store, file_into(message, MailboxRole::Archive)).await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert!(addresses(&it.store, message).await.is_empty());

    // The user moves it again between passes. It has no address here now, and it is still mail
    // the server holds: queued, not kept to this client.
    queue(&it.store, file_into(message, MailboxRole::Trash)).await;
    server.lock().unwrap().commands.clear();
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 0);
    assert_eq!(drained.still_queued, 1);
    assert!(changes(&server).is_empty(), "{:?}", changes(&server));

    for path in ["INBOX", "Archive"] {
        it.engine
            .sync(&mailbox(path), &cancel, now(), 200)
            .await
            .unwrap();
    }
    server.lock().unwrap().commands.clear();
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert_eq!(
        changes(&server),
        vec![
            "SELECT \"Archive\"".to_owned(),
            "UID MOVE 1 \"Trash\"".to_owned(),
        ]
    );
    assert_eq!(holds(&server, "Trash"), vec![1]);
}

/// A message held at two addresses — its copy in the inbox and one in Archive — is starred at
/// both, each UID in its own mailbox. Sent as one `UID STORE 10,7` in the inbox, the 7 would name
/// a different message there, which would be starred instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_operation_on_a_message_in_two_mailboxes_names_each_uid_in_its_own() {
    let (port, server) = serve(Uidplus::Yes).await;
    {
        let mut held = server.lock().unwrap();
        let other = RAW
            .replace("engine@example.test", "other@example.test")
            .replace("the engine", "something else");
        let inbox = held.mailboxes.get_mut("INBOX").unwrap();
        inbox.held.insert(7, other);
        let archive = held.mailboxes.get_mut("Archive").unwrap();
        archive.held.insert(7, RAW.to_owned());
        archive.next = 8;
    }
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    for path in ["INBOX", "Archive"] {
        it.engine
            .sync(&mailbox(path), &cancel, now(), 200)
            .await
            .unwrap();
    }
    let message = held(&it.store)
        .await
        .into_iter()
        .find(|(_, at)| at.len() == 2)
        .map(|(id, _)| id)
        .expect("the message held in both mailboxes");
    server.lock().unwrap().commands.clear();

    queue(
        &it.store,
        RemoteIntent::SetFlags {
            messages: vec![message],
            read: None,
            star: Some(Star::Starred),
        },
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    let mut sent = changes(&server);
    sent.sort();
    assert_eq!(
        sent,
        vec![
            "SELECT \"Archive\"".to_owned(),
            "SELECT \"INBOX\"".to_owned(),
            "UID STORE 10 +FLAGS (\\Flagged)".to_owned(),
            "UID STORE 7 +FLAGS (\\Flagged)".to_owned(),
        ],
        "one command per mailbox, never 10 and 7 together"
    );
}

// ---- the wait for a sync to find a message has an end ----

/// One pass as `mailo sync` and a watch run it: each of `paths` synced, then the outbox drained.
async fn pass(
    it: &mut Fixture,
    cancel: &CancellationToken,
    paths: &[&str],
    at: Timestamp,
) -> mail_core::runtime::SyncReport {
    for path in paths {
        it.engine
            .sync(&mailbox(path), cancel, at, 200)
            .await
            .unwrap();
    }
    it.engine.drain_outbox(cancel, at).await.unwrap()
}

/// Archived, where the server does not say where it put the message, and then trashed before
/// any sync found it: the trash waits. The window moved it to Trash here at once, and the undo
/// puts it back in Archive.
async fn archived_then_trashed(it: &mut Fixture, cancel: &CancellationToken) -> MessageId {
    it.engine
        .sync(&mailbox("INBOX"), cancel, now(), 200)
        .await
        .unwrap();
    let message = the_message(&it.store).await;
    queue(&it.store, file_into(message, MailboxRole::Archive)).await;
    queue_applied(
        &it.store,
        file_into(message, MailboxRole::Trash),
        vec![Change::MessageMailbox(message, MailboxRole::Trash)],
        vec![Change::MessageMailbox(message, MailboxRole::Archive)],
    )
    .await;
    let drained = it.engine.drain_outbox(cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert_eq!(drained.still_queued, 1, "the trash waits");
    message
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_waiting_on_a_message_no_sync_finds_is_refused_and_undone() {
    let (port, server) = serve(Uidplus::No).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let message = archived_then_trashed(&mut it, &cancel).await;
    // A star behind it, on the same message.
    queue(
        &it.store,
        RemoteIntent::SetFlags {
            messages: vec![message],
            read: None,
            star: Some(Star::Starred),
        },
    )
    .await;
    // Deleted from Archive by another client before this one ever saw it there.
    server
        .lock()
        .unwrap()
        .mailboxes
        .get_mut("Archive")
        .unwrap()
        .held
        .clear();
    server.lock().unwrap().commands.clear();

    for n in 1..SYNCS_TO_FIND {
        let drained = pass(&mut it, &cancel, &["INBOX", "Archive"], now()).await;
        assert_eq!(drained.still_queued, 2, "pass {n}: still waiting");
        assert!(
            drained.needs_attention.is_empty(),
            "{:?}",
            drained.needs_attention
        );
    }
    let drained = pass(&mut it, &cancel, &["INBOX", "Archive"], now()).await;

    assert_eq!(
        drained.still_queued, 0,
        "given up, and nothing held behind it"
    );
    assert_eq!(drained.outbox_settled, 0, "nothing was confirmed");
    assert_eq!(
        drained.needs_attention.len(),
        2,
        "{:?}",
        drained.needs_attention
    );
    assert!(
        drained.needs_attention[0].contains("3 syncs of Archive"),
        "{:?}",
        drained.needs_attention
    );
    assert_eq!(
        message_held(&it.store, message).await.mailbox,
        MailboxRole::Archive,
        "the trash is undone: Archive is where the server last put it"
    );
    assert!(
        changes(&server)
            .iter()
            .all(|c| !c.to_uppercase().starts_with("UID")),
        "nothing was sent for it: {:?}",
        changes(&server)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_waiting_on_a_message_is_sent_once_a_sync_finds_it_within_the_bound() {
    let (port, server) = serve(Uidplus::No).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let message = archived_then_trashed(&mut it, &cancel).await;
    // A server whose Archive shows the message late: not there for the first syncs.
    let hidden = server
        .lock()
        .unwrap()
        .mailboxes
        .get_mut("Archive")
        .unwrap()
        .held
        .remove(&1)
        .expect("the move put it in Archive");
    for _ in 1..SYNCS_TO_FIND {
        let drained = pass(&mut it, &cancel, &["INBOX", "Archive"], now()).await;
        assert_eq!(drained.still_queued, 1);
    }
    server
        .lock()
        .unwrap()
        .mailboxes
        .get_mut("Archive")
        .unwrap()
        .held
        .insert(1, hidden);
    server.lock().unwrap().commands.clear();

    let drained = pass(&mut it, &cancel, &["INBOX", "Archive"], now()).await;
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert_eq!(drained.still_queued, 0);
    assert!(
        drained.needs_attention.is_empty(),
        "{:?}",
        drained.needs_attention
    );
    assert!(
        changes(&server).ends_with(&[
            "SELECT \"Archive\"".to_owned(),
            "UID MOVE 1 \"Trash\"".to_owned(),
        ]),
        "{:?}",
        changes(&server)
    );
    assert_eq!(holds(&server, "Trash"), vec![1]);
    assert_eq!(
        message_held(&it.store, message).await.mailbox,
        MailboxRole::Trash
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passes_that_do_not_sync_the_folder_a_message_was_moved_into_do_not_count() {
    let (port, server) = serve(Uidplus::No).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    archived_then_trashed(&mut it, &cancel).await;

    // Syncs of the inbox alone, more than the bound: none of them could have found it.
    for _ in 0..SYNCS_TO_FIND * 2 {
        let drained = pass(&mut it, &cancel, &["INBOX"], now()).await;
        assert_eq!(drained.still_queued, 1);
        assert!(
            drained.needs_attention.is_empty(),
            "{:?}",
            drained.needs_attention
        );
    }
    // And a drain with no sync before it counts nothing at all.
    for _ in 0..PASSES_TO_FIND {
        let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
        assert_eq!(drained.still_queued, 1);
    }
    server.lock().unwrap().commands.clear();

    let drained = pass(&mut it, &cancel, &["INBOX", "Archive"], now()).await;
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert!(
        changes(&server).ends_with(&[
            "SELECT \"Archive\"".to_owned(),
            "UID MOVE 1 \"Trash\"".to_owned(),
        ]),
        "{:?}",
        changes(&server)
    );
}

// ---- a move split per mailbox and retried after its second part failed ----

/// A second message, in Work, of the same conversation as the one in the inbox.
const WORK: &str = "From: Ada Lovelace <ada@example.test>\r\n\
                    To: me@example.test\r\n\
                    Subject: Re: the engine\r\n\
                    Date: Wed, 15 Nov 2023 22:13:20 +0000\r\n\
                    Message-ID: <reply@example.test>\r\n\
                    In-Reply-To: <engine@example.test>\r\n\
                    References: <engine@example.test>\r\n\
                    \r\n\
                    More notes.\r\n";

/// The inbox's message and Work's, each synced and found here.
async fn in_two_mailboxes(
    it: &mut Fixture,
    server: &Shared,
    cancel: &CancellationToken,
) -> (MessageId, MessageId) {
    {
        let mut held = server.lock().unwrap();
        let work = held.mailboxes.get_mut("Work").unwrap();
        work.held.insert(3, WORK.to_owned());
        work.next = 4;
    }
    for path in ["INBOX", "Work"] {
        it.engine
            .sync(&mailbox(path), cancel, now(), 200)
            .await
            .unwrap();
    }
    let held = held(&it.store).await;
    let at = |path: &str| {
        held.iter()
            .find(|(_, at)| {
                at.iter()
                    .any(|r| matches!(r, RemoteRef::Imap { mailbox, .. } if mailbox == path))
            })
            .map(|(id, _)| *id)
            .expect("held")
    };
    (at("INBOX"), at("Work"))
}

fn later() -> Timestamp {
    now() + jiff::SignedDuration::from_hours(1)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_retried_after_its_second_mailbox_failed_moves_each_message_once() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    server.lock().unwrap().commands.clear();
    server.lock().unwrap().hang_up = Some(("Work".to_owned(), "UID MOVE".to_owned()));

    queue(
        &it.store,
        RemoteIntent::SetMailbox {
            messages: vec![inbox, work],
            role: MailboxRole::Trash,
        },
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 0);
    assert_eq!(drained.still_queued, 1, "retried, not given up");
    assert_eq!(holds(&server, "Trash"), vec![1], "the inbox's part went");

    let drained = it.engine.drain_outbox(&cancel, later()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert_eq!(
        changes(&server),
        vec![
            "SELECT \"INBOX\"".to_owned(),
            "UID MOVE 10 \"Trash\"".to_owned(),
            "SELECT \"Work\"".to_owned(),
            "UID MOVE 3 \"Trash\"".to_owned(),
            // The retry: nothing for the message already in Trash, where it would have been
            // moved out of Trash and back in under a new UID.
            "SELECT \"Work\"".to_owned(),
            "UID MOVE 3 \"Trash\"".to_owned(),
        ]
    );
    assert_eq!(holds(&server, "Trash"), vec![1, 2], "each moved once");
    assert!(holds(&server, "INBOX").is_empty());
    assert!(holds(&server, "Work").is_empty());
    assert_eq!(
        addresses(&it.store, inbox).await,
        vec![RemoteRef::Imap {
            mailbox: "Trash".to_owned(),
            uidvalidity: 60,
            uid: 1,
        }]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_copyuid_a_retried_move_waits_for_the_sync_then_moves_only_the_rest() {
    let (port, server) = serve(Uidplus::No).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    server.lock().unwrap().commands.clear();
    server.lock().unwrap().hang_up = Some(("Work".to_owned(), "UID MOVE".to_owned()));

    queue(
        &it.store,
        RemoteIntent::SetMailbox {
            messages: vec![inbox, work],
            role: MailboxRole::Trash,
        },
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.still_queued, 1);
    // Where the inbox's message went is not known until a sync of Trash finds it.
    let drained = pass(&mut it, &cancel, &["INBOX", "Work", "Trash"], later()).await;
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    let moves: Vec<String> = changes(&server)
        .into_iter()
        .filter(|c| c.starts_with("UID MOVE"))
        .collect();
    assert_eq!(
        moves,
        vec![
            "UID MOVE 10 \"Trash\"".to_owned(),
            "UID MOVE 3 \"Trash\"".to_owned(),
            "UID MOVE 3 \"Trash\"".to_owned(),
        ],
        "the first sent once, the second retried"
    );
    assert_eq!(holds(&server, "Trash"), vec![1, 2]);
    assert!(holds(&server, "Work").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_star_retried_after_its_second_mailbox_failed_is_set_again_harmlessly() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    server.lock().unwrap().commands.clear();
    server.lock().unwrap().hang_up = Some(("Work".to_owned(), "UID STORE".to_owned()));

    queue(
        &it.store,
        RemoteIntent::SetFlags {
            messages: vec![inbox, work],
            read: None,
            star: Some(Star::Starred),
        },
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.still_queued, 1);
    let drained = it.engine.drain_outbox(&cancel, later()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);

    // The inbox's part is sent twice. `+FLAGS` adds to what is there, so the second changes
    // nothing: the same is true of `-FLAGS` and of Gmail's `+X-GM-LABELS` and `-X-GM-LABELS`.
    let stores: Vec<String> = changes(&server)
        .into_iter()
        .filter(|c| c.starts_with("UID STORE"))
        .collect();
    assert_eq!(
        stores,
        vec![
            "UID STORE 10 +FLAGS (\\Flagged)".to_owned(),
            "UID STORE 3 +FLAGS (\\Flagged)".to_owned(),
            "UID STORE 10 +FLAGS (\\Flagged)".to_owned(),
            "UID STORE 3 +FLAGS (\\Flagged)".to_owned(),
        ]
    );
    assert_eq!(flagged(&server, "INBOX"), vec![10]);
    assert_eq!(flagged(&server, "Work"), vec![3]);
}

// ---- a split operation refused after its first part was done ----

/// Queue `intent` as the window does: `forward` applied here at once, `undo` kept to put it back.
async fn queue_applied(
    store: &Store,
    intent: RemoteIntent,
    forward: Vec<Change>,
    undo: Vec<Change>,
) {
    let mut write = store.write().await.unwrap();
    mail_core::write::apply(
        &mut write,
        &acct_account(),
        &Patch {
            id: ChangeId::generate(),
            changes: forward,
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    mail_core::write::enqueue(
        &mut write,
        &acct_account(),
        intent,
        &Patch {
            id: ChangeId::generate(),
            changes: undo,
        },
        None,
        now(),
    )
    .await
    .unwrap()
    .expect("queued");
    write.commit().await.unwrap();
}

/// The inbox's message and Work's trashed together, as the window does it: both shown in
/// Trash at once, and each put back where it was if the server refuses. Where each was.
async fn trash_both(
    store: &Store,
    inbox: MessageId,
    work: MessageId,
) -> (MailboxRole, MailboxRole) {
    let was = (
        message_held(store, inbox).await.mailbox,
        message_held(store, work).await.mailbox,
    );
    assert_ne!(was.0, MailboxRole::Trash);
    assert_ne!(was.1, MailboxRole::Trash);
    queue_applied(
        store,
        RemoteIntent::SetMailbox {
            messages: vec![inbox, work],
            role: MailboxRole::Trash,
        },
        vec![
            Change::MessageMailbox(inbox, MailboxRole::Trash),
            Change::MessageMailbox(work, MailboxRole::Trash),
        ],
        vec![
            Change::MessageMailbox(inbox, was.0),
            Change::MessageMailbox(work, was.1),
        ],
    )
    .await;
    was
}

fn refuse(server: &Shared, path: &str, command: &str) {
    server
        .lock()
        .unwrap()
        .refuse
        .push((path.to_owned(), command.to_owned()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_refused_in_its_second_mailbox_undoes_only_that_mailbox_here() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    refuse(&server, "Work", "UID MOVE");

    let (_, work_was) = trash_both(&it.store, inbox, work).await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(drained.still_queued, 0, "refused for good, not retried");
    assert_eq!(holds(&server, "Trash"), vec![1], "the inbox's part went");
    assert_eq!(holds(&server, "Work"), vec![3], "Work's was refused");
    assert_eq!(
        message_held(&it.store, inbox).await.mailbox,
        MailboxRole::Trash,
        "in Trash on the server, so in Trash here"
    );
    assert_eq!(
        message_held(&it.store, work).await.mailbox,
        work_was,
        "refused, so put back"
    );
    assert_eq!(
        drained.needs_attention.len(),
        1,
        "{:?}",
        drained.needs_attention
    );
    let said = &drained.needs_attention[0];
    assert!(said.contains("Done only in part"), "{said}");
    assert!(said.contains("did this in INBOX"), "{said}");
    assert!(said.contains("refused it in Work"), "{said}");
    assert!(
        said.contains("not permitted"),
        "the server's reason: {said}"
    );
}

/// What each mailbox's part came to is written down before the next is asked for: an app killed
/// between them has the first one's messages where the server put them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_killed_before_its_second_mailbox_has_kept_where_the_first_part_went() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    server.lock().unwrap().silent = Some(("Work".to_owned(), "UID MOVE".to_owned()));

    trash_both(&it.store, inbox, work).await;
    let asked = async {
        let moves = || {
            let server = server.lock().unwrap();
            let moves = server.commands.iter().filter(|c| c.starts_with("UID MOVE"));
            moves.count()
        };
        while moves() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        drained = it.engine.drain_outbox(&cancel, now()) => panic!("answered: {drained:?}"),
        () = asked => {}
    }

    assert_eq!(
        addresses(&it.store, inbox).await,
        [RemoteRef::Imap {
            mailbox: "Trash".to_owned(),
            uidvalidity: server.lock().unwrap().mailboxes["Trash"].validity,
            uid: 1,
        }]
    );
}

/// A UID names a message only in its own mailbox: a colour given to a conversation in two of them
/// is set in each, on the message it was given to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flag_colour_across_two_mailboxes_is_set_in_each_on_its_own_message() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;

    queue(
        &it.store,
        RemoteIntent::SetFlag {
            messages: vec![inbox, work],
            hue: mail_domain::Hue::Red,
        },
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert_eq!(flagged(&server, "INBOX"), vec![10]);
    assert_eq!(flagged(&server, "Work"), vec![3]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_star_refused_in_its_second_mailbox_stays_on_the_message_the_server_starred() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    refuse(&server, "Work", "UID STORE");

    queue_applied(
        &it.store,
        RemoteIntent::SetFlags {
            messages: vec![inbox, work],
            read: None,
            star: Some(Star::Starred),
        },
        vec![
            Change::MessageStar(inbox, Star::Starred),
            Change::MessageStar(work, Star::Starred),
        ],
        vec![
            Change::MessageStar(inbox, Star::Unstarred),
            Change::MessageStar(work, Star::Unstarred),
        ],
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(drained.still_queued, 0);
    assert_eq!(flagged(&server, "INBOX"), vec![10]);
    assert!(flagged(&server, "Work").is_empty());
    assert_eq!(message_held(&it.store, inbox).await.star, Star::Starred);
    assert_eq!(message_held(&it.store, work).await.star, Star::Unstarred);
    assert_eq!(
        drained.needs_attention.len(),
        1,
        "{:?}",
        drained.needs_attention
    );
    assert!(
        drained.needs_attention[0].contains("Done only in part"),
        "{:?}",
        drained.needs_attention
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_whose_second_mailbox_failed_for_now_stays_whole_and_goes_on_retry() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    server.lock().unwrap().hang_up = Some(("Work".to_owned(), "UID MOVE".to_owned()));

    trash_both(&it.store, inbox, work).await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.still_queued, 1, "retried, not given up");
    assert!(
        drained.needs_attention.is_empty(),
        "{:?}",
        drained.needs_attention
    );
    assert_eq!(
        message_held(&it.store, inbox).await.mailbox,
        MailboxRole::Trash
    );
    assert_eq!(
        message_held(&it.store, work).await.mailbox,
        MailboxRole::Trash
    );

    let drained = it.engine.drain_outbox(&cancel, later()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);
    assert!(drained.needs_attention.is_empty());
    assert_eq!(holds(&server, "Trash"), vec![1, 2]);
    assert_eq!(
        message_held(&it.store, inbox).await.mailbox,
        MailboxRole::Trash
    );
    assert_eq!(
        message_held(&it.store, work).await.mailbox,
        MailboxRole::Trash
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_refused_in_every_mailbox_is_undone_whole() {
    let (port, server) = serve(Uidplus::Yes).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    refuse(&server, "INBOX", "UID MOVE");
    refuse(&server, "Work", "UID MOVE");

    let (inbox_was, work_was) = trash_both(&it.store, inbox, work).await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert_eq!(drained.still_queued, 0);
    assert!(holds(&server, "Trash").is_empty());
    assert_eq!(message_held(&it.store, inbox).await.mailbox, inbox_was);
    assert_eq!(message_held(&it.store, work).await.mailbox, work_was);
    assert_eq!(
        drained.needs_attention.len(),
        1,
        "{:?}",
        drained.needs_attention
    );
    assert!(
        !drained.needs_attention[0].contains("in part"),
        "nothing was done: {:?}",
        drained.needs_attention
    );
}

/// Without `COPYUID` the inbox's message waits to be found in Trash, and the retry of the rest
/// waits with it until it is given up. The message is in Trash on the server, and stays
/// there here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_split_trash_given_up_while_waiting_leaves_the_part_that_went_in_trash() {
    let (port, server) = serve(Uidplus::No).await;
    let mut it = engine(port).await;
    let cancel = CancellationToken::new();
    let (inbox, work) = in_two_mailboxes(&mut it, &server, &cancel).await;
    server.lock().unwrap().hang_up = Some(("Work".to_owned(), "UID MOVE".to_owned()));

    let (_, work_was) = trash_both(&it.store, inbox, work).await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.still_queued, 1);
    assert!(addresses(&it.store, inbox).await.is_empty(), "waiting");

    // Passes that never sync Trash, until the wait is given up.
    let mut given_up = None;
    for _ in 0..=PASSES_TO_FIND {
        let drained = pass(&mut it, &cancel, &["INBOX"], later()).await;
        if !drained.needs_attention.is_empty() {
            given_up = Some(drained);
            break;
        }
    }
    let drained = given_up.expect("given up within the bound");
    assert_eq!(drained.still_queued, 0);
    assert_eq!(holds(&server, "Work"), vec![3], "the rest never went");
    assert_eq!(
        message_held(&it.store, inbox).await.mailbox,
        MailboxRole::Trash,
        "in Trash on the server, so left there"
    );
    assert_eq!(message_held(&it.store, work).await.mailbox, work_was);
    assert!(
        drained.needs_attention[0].contains("already in Trash are left there"),
        "{:?}",
        drained.needs_attention
    );
}
