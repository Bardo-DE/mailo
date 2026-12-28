//! IMAP over a real socket: engine, drive loop, transport, session, backend, assembly, store.
//!
//! The same CLI works through the IMAP backend, and killing the app mid-sync and restarting
//! produces no duplicates. Proving that against Gmail needs an OAuth client registration nobody
//! can supply from a source tree. Proving it against *an* IMAP server does not — and the parts
//! most likely to be wrong are not Google-specific.
//!
//! The server authenticates with `LOGIN`, because that is what every IMAP server except Gmail
//! does.

use crate::fixture::{acct_account, inbox, now};
use jiff::Timestamp;
use mail_auth::Credential;
use mail_auth::SecretText;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::ImapEngine;
use mail_core::{Store, read};
use mail_domain::*;
use mail_proto::backend::{Authenticate, ImapBackend};
use mail_proto::{ImapAuth, ImapCommand, ImapSession};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const PASSWORD: &str = "s3cr3t";

/// Two messages, with the awkwardness that matters on this protocol: a literal in the body, and
/// a subject that needs encoded-word decoding.
fn maildrop() -> Vec<(u32, String)> {
    vec![
        (
            101,
            "From: Ada Lovelace <ada@example.test>\r\n\
             To: me@example.test\r\n\
             Subject: lunch on friday\r\n\
             Date: Tue, 14 Nov 2023 22:13:20 +0000\r\n\
             Message-ID: <first@example.test>\r\n\
             \r\n\
             Shall we say one o'clock?\r\n"
                .to_owned(),
        ),
        (
            102,
            "From: Bob <bob@example.test>\r\n\
             To: me@example.test\r\n\
             Subject: =?utf-8?B?ZMOpasOgIHZ1?=\r\n\
             Date: Tue, 14 Nov 2023 23:13:20 +0000\r\n\
             Message-ID: <second@example.test>\r\n\
             \r\n\
             a body containing a line that looks like a tag:\r\n\
             A1 OK not really\r\n"
                .to_owned(),
        ),
    ]
}

/// What the server holds under `fault`: the maildrop, and for [`Fault::Unreadable`] a third
/// message with no header in it, which no parser can read as a message.
fn maildrop_under(fault: Fault) -> Vec<(u32, String)> {
    let mut held = maildrop();
    if fault == Fault::Unreadable {
        held.push((103, "this is not a message".to_owned()));
    }
    held
}

/// How the server should behave when a fetch or a listing arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// Answer everything.
    None,
    /// Drop the connection partway through the first body fetch, once.
    DropDuringFetch,
    /// List folders the way Exchange Online does: atoms where a name needs no quotes, `Inbox`
    /// in mixed case, a `\Noselect` parent, and special-use flags with no `SPECIAL-USE`.
    Exchange,
    /// Answer `LIST` and `LSUB` with nothing at all.
    NoFolders,
    /// Answer everything, and hold a third message that is not a message.
    Unreadable,
    /// Say nothing to the first command that begins with this.
    SilentOnce(&'static str),
}

/// The mailbox's `UIDVALIDITY`, which a test can change under the client.
///
/// One per server rather than a `static`: these tests run in parallel in one binary, and a
/// shared one would have each test changing the mailbox out from under the others.
type Validity = Arc<AtomicUsize>;

/// How many messages the server still admits to having, from the front of the maildrop.
///
/// Dropping one is how a message deleted on another device looks from here.
type Present = Arc<AtomicUsize>;

/// Flags the server holds per UID, so a `UID STORE` can be observed on the next fetch.
///
/// Without this the server answered `OK stored` and then reported the original flags for ever,
/// which would let a round-trip test pass while nothing round-tripped.
type Flags = Arc<Mutex<std::collections::BTreeMap<u32, Vec<String>>>>;

/// Messages the server was asked to store with `APPEND`, as it received them.
type Appended = Arc<Mutex<Vec<String>>>;

/// Everything a test can change about the server while the client is talking to it.
///
/// One handle rather than four arguments: each of these grew in separately as a test needed it,
/// and by the fourth the session signature said nothing about what any of them were for.
#[derive(Clone)]
struct ServerState {
    validity: Validity,
    present: Present,
    flags: Flags,
    appended: Appended,
}

#[derive(Debug, Default)]
struct Seen {
    commands: Vec<String>,
    /// How many connections the client opened.
    connections: usize,
}

type Shared = Arc<Mutex<Seen>>;

/// An IMAP server on a real socket. Only as much of RFC 3501 as the client uses, but the bytes
/// are genuine — including literals, which is where a parser that counts wrongly corrupts mail.
async fn serve(seen: Shared, fault: Fault) -> (u16, Validity) {
    let (port, validity, _present) = serve_full(seen, fault).await;
    (port, validity)
}

async fn serve_full(seen: Shared, fault: Fault) -> (u16, Validity, Present) {
    let (port, validity, present, _flags) = serve_flags(seen, fault).await;
    (port, validity, present)
}

async fn serve_flags(seen: Shared, fault: Fault) -> (u16, Validity, Present, Flags) {
    let (port, v, p, f, _a) = serve_appending(seen, fault).await;
    (port, v, p, f)
}

async fn serve_appending(seen: Shared, fault: Fault) -> (u16, Validity, Present, Flags, Appended) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let faulted = Arc::new(AtomicUsize::new(0));
    let validity: Validity = Arc::new(AtomicUsize::new(42));
    let present: Present = Arc::new(AtomicUsize::new(maildrop().len()));
    let flags: Flags = Arc::new(Mutex::new(
        maildrop()
            .iter()
            .map(|(uid, _)| (*uid, vec!["\\Seen".to_owned()]))
            .collect(),
    ));
    let appended: Appended = Arc::new(Mutex::new(Vec::new()));
    let state = ServerState {
        validity: validity.clone(),
        present: present.clone(),
        flags: flags.clone(),
        appended: appended.clone(),
    };
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(session(
                sock,
                seen.clone(),
                fault,
                faulted.clone(),
                state.clone(),
            ));
        }
    });
    (port, validity, present, flags, appended)
}

async fn session(
    mut sock: tokio::net::TcpStream,
    seen: Shared,
    fault: Fault,
    faulted: Arc<AtomicUsize>,
    state: ServerState,
) {
    let ServerState {
        validity,
        present,
        flags,
        appended,
    } = state;
    seen.lock().unwrap().connections += 1;
    if sock
        .write_all(b"* OK [CAPABILITY IMAP4rev1 UNSELECT] server ready\r\n")
        .await
        .is_err()
    {
        return;
    }

    let mut drop = maildrop_under(fault);
    drop.truncate(present.load(Ordering::SeqCst));
    let mut buf = Vec::new();
    let mut idle_tag: Option<String> = None;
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

            let mut parts = line.splitn(2, ' ');
            let tag = parts.next().unwrap_or("*").to_owned();
            let rest = parts.next().unwrap_or("").to_owned();
            let upper = rest.to_uppercase();

            // Recorded without arguments for LOGIN: the argument is the password.
            seen.lock()
                .unwrap()
                .commands
                .push(if upper.starts_with("LOGIN") {
                    "LOGIN".to_owned()
                } else {
                    rest.clone()
                });

            if matches!(fault, Fault::SilentOnce(command) if upper.starts_with(command))
                && faulted.fetch_add(1, Ordering::SeqCst) == 0
            {
                continue;
            }

            let reply = if upper.starts_with("CAPABILITY") {
                format!("* CAPABILITY IMAP4rev1 UIDPLUS MOVE UNSELECT\r\n{tag} OK done\r\n")
            } else if upper.starts_with("LOGIN") {
                format!("{tag} OK logged in\r\n")
            } else if upper.starts_with("LIST") {
                match fault {
                    Fault::Exchange => format!(
                        "* LIST (\\HasNoChildren) \"/\" Archive\r\n\
                         * LIST (\\Noselect \\HasChildren) \"/\" Calendar\r\n\
                         * LIST (\\HasNoChildren) \"/\" \"Calendar/Birthdays\"\r\n\
                         * LIST (\\HasNoChildren \\Trash) \"/\" \"Deleted Items\"\r\n\
                         * LIST (\\HasNoChildren \\Drafts) \"/\" Drafts\r\n\
                         * LIST (\\Marked \\HasChildren) \"/\" Inbox\r\n\
                         * LIST (\\HasNoChildren \\Junk) \"/\" \"Junk Email\"\r\n\
                         * LIST (\\HasNoChildren) \"/\" Outbox\r\n\
                         * LIST (\\HasNoChildren \\Sent) \"/\" \"Sent Items\"\r\n\
                         {tag} OK LIST completed.\r\n"
                    ),
                    Fault::NoFolders => format!("{tag} OK LIST completed.\r\n"),
                    Fault::None
                    | Fault::DropDuringFetch
                    | Fault::Unreadable
                    | Fault::SilentOnce(_) => format!(
                        "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
                         * LIST (\\HasNoChildren \\Sent) \"/\" \"Sent\"\r\n\
                         * LIST (\\HasNoChildren \\Drafts) \"/\" \"Drafts\"\r\n\
                         {tag} OK done\r\n"
                    ),
                }
            } else if upper.starts_with("LSUB") {
                match fault {
                    Fault::Exchange => format!(
                        "* LSUB () \"/\" Inbox\r\n* LSUB () \"/\" \"Sent Items\"\r\n\
                         {tag} OK LSUB completed.\r\n"
                    ),
                    Fault::NoFolders => format!("{tag} OK LSUB completed.\r\n"),
                    Fault::None
                    | Fault::DropDuringFetch
                    | Fault::Unreadable
                    | Fault::SilentOnce(_) => {
                        format!("* LSUB () \"/\" \"INBOX\"\r\n{tag} OK done\r\n")
                    }
                }
            } else if upper.starts_with("ENABLE") {
                format!("* ENABLED QRESYNC\r\n{tag} OK enabled\r\n")
            } else if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
                // What the mailbox holds as it is selected, as a real server reports it, and
                // not as it was when the connection opened: the client keeps one for a pass.
                drop = maildrop_under(fault);
                drop.truncate(present.load(Ordering::SeqCst));
                let validity = validity.load(Ordering::SeqCst);
                // Asked to resynchronise, a QRESYNC server says what went: here, whatever has
                // been taken out of the maildrop, and then a range far above any UID it ever
                // issued, because servers do send those and only held UIDs may be acted on.
                let vanished = if upper.contains("(QRESYNC") {
                    let gone: Vec<String> = maildrop_under(fault)
                        .iter()
                        .map(|(uid, _)| *uid)
                        .filter(|uid| !drop.iter().any(|(held, _)| held == uid))
                        .map(|uid| uid.to_string())
                        .chain(["200:4294967295".to_owned()])
                        .collect();
                    format!("* VANISHED (EARLIER) {}\r\n", gone.join(","))
                } else {
                    String::new()
                };
                // One past the last UID it holds, as a real server's is.
                let uidnext = drop.last().map_or(101, |(uid, _)| uid + 1);
                let exists = drop.len();
                format!(
                    "* {exists} EXISTS\r\n\
                     * OK [UIDVALIDITY {validity}] uids valid\r\n\
                     * OK [UIDNEXT {uidnext}] next\r\n\
                     * OK [HIGHESTMODSEQ 7788] modseq\r\n\
                     {vanished}\
                     {tag} OK [READ-ONLY] done\r\n"
                )
            } else if upper.starts_with("UID FETCH") {
                if upper.contains("BODY.PEEK[]") {
                    if fault == Fault::DropDuringFetch
                        && faulted.fetch_add(1, Ordering::SeqCst) == 0
                    {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "half of one message, then the socket dies: a crash mid-sync, from the side the client cannot distinguish from a train going into a tunnel"
                        )]
                        let _ = sock
                            .write_all(b"* 1 FETCH (UID 101 BODY[] {40}\r\nFrom: Ada Lovelace <ad")
                            .await;
                        return;
                    }
                    bodies(&drop, &upper, &tag)
                } else if upper.contains("BODY.PEEK[HEADER]") {
                    headers(&drop, &upper, &tag)
                } else {
                    envelopes(&drop, &upper, &tag, &flags)
                }
            } else if upper.starts_with("UID MOVE") || upper.starts_with("UID COPY") {
                format!("{tag} OK done\r\n")
            } else if upper.starts_with("UID SEARCH") {
                let uids: Vec<String> = drop.iter().map(|(uid, _)| uid.to_string()).collect();
                format!("* SEARCH {}\r\n{tag} OK done\r\n", uids.join(" "))
            } else if upper.starts_with("UID STORE") {
                apply_store(&rest, &flags);
                format!("{tag} OK stored\r\n")
            } else if upper.starts_with("LOGOUT") {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = sock
                    .write_all(format!("* BYE\r\n{tag} OK done\r\n").as_bytes())
                    .await;
                return;
            } else if upper.starts_with("APPEND") {
                // `{n}` then the bytes. The count is authoritative: read exactly that many,
                // which is what a client desynchronising the connection gets wrong.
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
                appended
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&body).to_string());
                // The trailing CRLF after the literal.
                if buf.starts_with(b"\r\n") {
                    buf.drain(..2);
                }
                format!("{tag} OK [APPENDUID 42 103] done\r\n")
            } else if upper.starts_with("IDLE") {
                // `+ idling`, then something to report. A real server would park here until it
                // had news; this one has news immediately, which is the case worth testing —
                // the parking itself is the client's cancellation problem, covered separately.
                //
                // The tag is remembered, because `DONE` arrives with no tag of its own and must
                // be answered with the IDLE's. Replying with anything else leaves the client
                // waiting for a completion that never comes, which is what this fixture did on
                // its first run.
                idle_tag = Some(tag.clone());
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "one write. Two writes often arrive as two reads on Linux and as one on Windows, and a client that handles only the split form parks on the coalesced one: the server is waiting for DONE and sends nothing more"
                )]
                let _ = sock.write_all(b"+ idling\r\n* 3 EXISTS\r\n").await;
                continue;
            } else if tag.eq_ignore_ascii_case("DONE") {
                match idle_tag.take() {
                    Some(idle) => format!("{idle} OK idle done\r\n"),
                    None => "* BAD DONE without IDLE\r\n".to_owned(),
                }
            } else if upper.starts_with("NOOP") || upper.starts_with("UNSELECT") {
                format!("{tag} OK done\r\n")
            } else {
                format!("{tag} BAD unknown command\r\n")
            };

            if sock.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

/// `UID FETCH` of envelopes: enough for the client to learn what exists.
/// Apply `UID STORE <set> (+|-)FLAGS (\Seen \Flagged)` to what the server holds.
fn apply_store(command: &str, flags: &Flags) {
    let upper = command.to_uppercase();
    let adding = !upper.contains("-FLAGS");
    let Some(open) = command.find('(') else {
        return;
    };
    let Some(close) = command.rfind(')') else {
        return;
    };
    let named: Vec<String> = command[open + 1..close]
        .split_whitespace()
        .map(str::to_owned)
        .collect();

    let uids: Vec<u32> = upper
        .strip_prefix("UID STORE ")
        .and_then(|rest| rest.split(' ').next())
        .map(|set| set.split(',').filter_map(|n| n.parse().ok()).collect())
        .unwrap_or_default();

    let mut held = flags.lock().unwrap();
    for uid in uids {
        let entry = held.entry(uid).or_default();
        for flag in &named {
            let present = entry.iter().any(|f| f.eq_ignore_ascii_case(flag));
            match (adding, present) {
                (true, false) => entry.push(flag.clone()),
                (false, true) => entry.retain(|f| !f.eq_ignore_ascii_case(flag)),
                _ => {}
            }
        }
    }
}

fn envelopes(drop: &[(u32, String)], upper: &str, tag: &str, flags: &Flags) -> String {
    let listed = wanted(upper, drop);
    let mut out = String::new();
    for (seq, (uid, raw)) in drop
        .iter()
        .enumerate()
        .filter(|(_, (uid, _))| listed.contains(uid))
    {
        let subject = raw
            .lines()
            .find_map(|l| l.strip_prefix("Subject: "))
            .unwrap_or("");
        let thread = if upper.contains("X-GM-THRID") {
            format!(" X-GM-THRID {uid}")
        } else {
            String::new()
        };
        let from_email = if *uid == 101 { "ada" } else { "bob" };
        let held = flags
            .lock()
            .unwrap()
            .get(uid)
            .cloned()
            .unwrap_or_default()
            .join(" ");
        out.push_str(&format!(
            "* {} FETCH (UID {uid} FLAGS ({held}) INTERNALDATE \"14-Nov-2023 22:13:20 +0000\" \
             ENVELOPE (\"Tue, 14 Nov 2023 22:13:20 +0000\" \"{subject}\" \
             ((NIL NIL \"{from_email}\" \"example.test\")) NIL NIL \
             ((NIL NIL \"me\" \"example.test\")) NIL NIL NIL NIL){thread})\r\n",
            seq + 1
        ));
    }
    out.push_str(&format!("{tag} OK done\r\n"));
    out
}

/// Which UIDs a `UID FETCH <set>` names, in the order a server answers them: mailbox order.
///
/// Not the order the set was written in. RFC 3501 does not promise request order, and Gmail
/// answers `UID FETCH 9,3` with 3 first. This fake used to answer in request order, which is
/// how a client that paired replies with requests by position passed every test here and then
/// scrambled a real mailbox the day it started asking newest-first.
fn wanted(upper: &str, drop: &[(u32, String)]) -> Vec<u32> {
    let set = upper
        .strip_prefix("UID FETCH ")
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or("");
    if let Some((from, _)) = set.split_once(':') {
        // `from:*` names every UID from `from` up, and the last one the server has when none is:
        // `*` is the highest UID, so the range is never empty on a mailbox that holds mail.
        let from: u32 = from.parse().unwrap_or(1);
        let above: Vec<u32> = drop
            .iter()
            .map(|(uid, _)| *uid)
            .filter(|uid| *uid >= from)
            .collect();
        if above.is_empty() {
            return drop.last().map(|(uid, _)| *uid).into_iter().collect();
        }
        return above;
    }
    let mut uids: Vec<u32> = set.split(',').filter_map(|n| n.parse().ok()).collect();
    uids.sort_unstable();
    uids
}

fn headers(drop: &[(u32, String)], upper: &str, tag: &str) -> String {
    let mut out = String::new();
    for uid in wanted(upper, drop) {
        let Some((_, raw)) = drop.iter().find(|(u, _)| *u == uid) else {
            continue;
        };
        let head = raw.split("\r\n\r\n").next().unwrap_or("").to_owned() + "\r\n\r\n";
        out.push_str(&format!(
            "* 1 FETCH (UID {uid} FLAGS (\\Seen) BODY[HEADER] {{{}}}\r\n{head})\r\n",
            head.len()
        ));
    }
    out.push_str(&format!("{tag} OK done\r\n"));
    out
}

fn bodies(drop: &[(u32, String)], upper: &str, tag: &str) -> String {
    let mut out = String::new();
    for uid in wanted(upper, drop) {
        let Some((_, raw)) = drop.iter().find(|(u, _)| *u == uid) else {
            continue;
        };
        // A literal, with a byte count the client must honour — including the body line that
        // begins with what looks like a tagged response.
        out.push_str(&format!(
            "* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n{raw})\r\n",
            raw.len()
        ));
    }
    out.push_str(&format!("{tag} OK done\r\n"));
    out
}

fn plan(port: u16) -> AccountPlan {
    AccountPlan {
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
    }
}

fn caps() -> AccountCaps {
    caps_with(Condstore::Absent)
}

fn caps_with(condstore: Condstore) -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
        folders: FolderRoles::default(),
        condstore,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: now(),
    }
}

struct Fixture {
    store: Arc<Store>,
    engine: ImapEngine,
    _dir: tempfile::TempDir,
}

/// An engine wired to the server on `port`, sharing `dir` so a restart sees the same database.
async fn engine(port: u16, dir: tempfile::TempDir) -> Fixture {
    engine_with(port, dir, caps()).await
}

async fn engine_with(port: u16, dir: tempfile::TempDir, caps: AccountCaps) -> Fixture {
    let store = Arc::new(Store::open(&dir.path().join("mail.db")).await.unwrap());
    seed::add(&store, &acct_account(), "me@example.test").await;
    let engine = engine_over(port, store.clone(), caps);
    Fixture {
        store,
        engine,
        _dir: dir,
    }
}

/// An engine wired to the server on `port` over a store that already holds the account, as the
/// next pass's engine is: built afresh, remembering nothing but what the store does.
fn engine_over(port: u16, store: Arc<Store>, caps: AccountCaps) -> ImapEngine {
    let secrets = mail_auth::Vault::in_memory();
    secrets
        .blocking_set(
            &mail_auth::Entry::new(&acct_account(), mail_auth::Slot::IncomingPassword),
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
        caps,
        Box::new(move |authenticate, commands: Vec<ImapCommand>| {
            let mut all = Vec::new();
            if authenticate == Authenticate::First {
                // LOGIN, not XOAUTH2. The backend no longer decides this.
                all.push(ImapCommand::Login);
            }
            all.extend(commands);
            ImapSession::new(auth.clone(), all)
        }),
    );
    ImapEngine::new(acct_account(), plan(port), backend, store, secrets.clone())
}

/// How many messages the store holds.
async fn count(store: &Store) -> u64 {
    seed::count(store, seed::Table::Message).await
}

/// Every conversation held, newest first, at most `limit`.
async fn listed(store: &Store, limit: u32) -> Vec<ThreadSummary> {
    in_read!(store, |reader| read::threads(
        &mut reader,
        &Query {
            filter: Filter::All,
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq { after: None, limit },
        },
        now()
    )
    .await
    .unwrap()
    .items)
}

/// The conversation `id`, with the ids of its messages.
async fn thread_held(store: &Store, id: ThreadId) -> Thread {
    in_read!(store, |reader| read::thread(&mut reader, id)
        .await
        .unwrap()
        .expect("the conversation is held"))
}

/// The newest conversation, and its messages.
async fn thread_of(store: &Store) -> (ThreadId, Vec<Message>) {
    let id = listed(store, 10).await.first().expect("a thread").id;
    let loaded = thread_held(store, id).await;
    let mut messages = Vec::new();
    for held in &loaded.messages {
        messages.extend(message_held(store, *held).await);
    }
    (id, messages)
}

/// Apply `op` to the newest thread locally and queue what it asks of the server.
async fn act(store: &Store, caps: &AccountCaps, op: Op) -> ThreadId {
    let (id, messages) = thread_of(store).await;
    let loaded = thread_held(store, id).await;
    let applied = op.apply(&Target::Threads(vec![id]), &loaded, &messages, caps, now());
    let mut write = store.write().await.unwrap();
    mail_core::write::apply(
        &mut write,
        &acct_account(),
        &applied.forward,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    if let Some(intent) = applied.remote {
        mail_core::write::enqueue(
            &mut write,
            &acct_account(),
            intent,
            &applied.inverse,
            None,
            now(),
        )
        .await
        .unwrap();
    }
    write.commit().await.unwrap();
    id
}

/// The message `id`, if it is held.
async fn message_held(store: &Store, id: MessageId) -> Option<Message> {
    in_read!(store, |reader| read::message(&mut reader, id)
        .await
        .unwrap())
}

/// The place kept for the inbox, if one is.
async fn inbox_cursor(store: &Store) -> Option<SyncCursor> {
    in_read!(store, |reader| mail_store::sync::cursor(
        &mut reader,
        &inbox()
    )
    .await
    .unwrap())
}

/// The folders the account holds, as the server listed them.
async fn folders_held(store: &Store) -> Vec<Folder> {
    in_read!(store, |reader| mail_store::folder::list(
        &mut reader,
        &acct_account()
    )
    .await
    .unwrap()
    .into_iter()
    .map(|stored| stored.folder)
    .collect())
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_whole_sync_over_a_real_socket_lands_mail_in_the_store() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen.clone(), Fault::None).await;
    let mut it = engine(port, tempfile::tempdir().unwrap()).await;
    let cancel = CancellationToken::new();

    let report = it
        .engine
        .sync(&inbox(), &cancel, now(), 200)
        .await
        .expect("a sync over IMAP");
    // The fixture holds exactly two, and `> 0` is true of a pass that fetched the same header
    // eight times as well as of one that did its job.
    assert_eq!(report.headers_fetched, 2, "{report:?}");

    let bodies = it
        .engine
        .fetch_bodies(&inbox(), &cancel, now(), 100)
        .await
        .expect("bodies");
    assert_eq!(bodies.bodies_fetched, 2, "{bodies:?}");

    assert_eq!(
        count(&it.store).await,
        2,
        "both messages should have landed"
    );

    // It authenticated with LOGIN, which is the whole point of the factory owning the mechanism.
    let seen = seen.lock().unwrap();
    assert!(
        seen.commands.iter().any(|c| c == "LOGIN"),
        "never logged in: {:?}",
        seen.commands
    );
    assert!(
        !seen.commands.iter().any(|c| c.contains("XOAUTH2")),
        "a password account tried XOAUTH2: {:?}",
        seen.commands
    );
}

/// A whole pass over two mailboxes — the reachability check, capabilities and folders, then for
/// each its survey, headers, flags and bodies — goes on one connection, signed in once, with a
/// `SELECT` or `EXAMINE` between the mailboxes. Each operation used to open its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_over_two_mailboxes_signs_in_once_on_one_connection() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen.clone(), Fault::None).await;
    let mut it = engine(port, tempfile::tempdir().unwrap()).await;
    let cancel = CancellationToken::new();
    let sent = MailboxRef {
        account: acct_account(),
        path: "Sent".to_owned(),
    };

    it.engine.reachable().await.unwrap();
    it.engine.refresh_caps(&cancel).await.unwrap();
    let mut bodies_fetched = 0;
    for mailbox in [inbox(), sent] {
        let report = it.engine.sync(&mailbox, &cancel, now(), 200).await.unwrap();
        assert_eq!(report.headers_fetched, 2, "{report:?}");
        it.engine.sweep(&mailbox, &cancel, now()).await.unwrap();
        let bodies = it
            .engine
            .fetch_bodies(&mailbox, &cancel, now(), 100)
            .await
            .unwrap();
        bodies_fetched += bodies.bodies_fetched;
    }
    // The fixture's Sent holds the inbox's two messages, already whole by then.
    assert_eq!(bodies_fetched, 2);
    it.engine.drain_outbox(&cancel, now()).await.unwrap();

    let seen = seen.lock().unwrap();
    assert_eq!(seen.connections, 1, "{:?}", seen.commands);
    let logins = seen.commands.iter().filter(|c| *c == "LOGIN").count();
    assert_eq!(logins, 1, "{:?}", seen.commands);
    let selects = seen
        .commands
        .iter()
        .filter(|c| c.contains("\"Sent\""))
        .count();
    assert!(selects > 0, "Sent was never selected: {:?}", seen.commands);
}

/// Between operations on one connection the mailbox the last one selected is left with
/// `UNSELECT`, and letting the connection go says `LOGOUT` on it: the next operation opens
/// another rather than finding one held open since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mailboxes_are_left_between_operations_and_the_connection_logs_out_when_let_go() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen.clone(), Fault::None).await;
    let mut it = engine(port, tempfile::tempdir().unwrap()).await;
    let cancel = CancellationToken::new();

    it.engine.reachable().await.unwrap();
    it.engine.refresh_caps(&cancel).await.unwrap();
    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    it.engine.let_go().await;
    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();

    let seen = seen.lock().unwrap();
    assert_eq!(seen.connections, 2, "{:?}", seen.commands);
    let mut selected = false;
    for command in &seen.commands {
        let upper = command.to_uppercase();
        if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
            assert!(
                !selected,
                "selected again with no UNSELECT: {:?}",
                seen.commands
            );
            selected = true;
        } else if upper.starts_with("UNSELECT") || upper.starts_with("LOGOUT") || command == "LOGIN"
        {
            selected = false;
        }
    }
    assert!(
        seen.commands.iter().any(|c| c == "UNSELECT"),
        "{:?}",
        seen.commands
    );
    assert_eq!(
        seen.commands.iter().filter(|c| *c == "LOGOUT").count(),
        1,
        "{:?}",
        seen.commands
    );
}

/// A connection the server drops partway through an operation is not kept: the next operation
/// opens a new one and signs in there, and goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_dropped_connection_the_next_operation_opens_another() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen.clone(), Fault::DropDuringFetch).await;
    let mut it = engine(port, tempfile::tempdir().unwrap()).await;
    let cancel = CancellationToken::new();

    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    assert_eq!(seen.lock().unwrap().connections, 1);
    // Dies partway through the body: reported in the report, as before.
    let bodies = it
        .engine
        .fetch_bodies(&inbox(), &cancel, now(), 100)
        .await
        .unwrap();
    assert_eq!(bodies.bodies_fetched, 0, "{bodies:?}");
    let bodies = it
        .engine
        .fetch_bodies(&inbox(), &cancel, now(), 100)
        .await
        .unwrap();
    assert_eq!(bodies.bodies_fetched, 2, "{bodies:?}");

    let seen = seen.lock().unwrap();
    assert_eq!(seen.connections, 2, "{:?}", seen.commands);
    let logins = seen.commands.iter().filter(|c| *c == "LOGIN").count();
    assert_eq!(logins, 2, "{:?}", seen.commands);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn headers_are_peeked_so_a_sync_does_not_mark_the_mailbox_read() {
    // BODY.PEEK[HEADER], never BODY[HEADER]. Getting this wrong marks every message in the
    // user's mailbox read, on every other device, as a side effect of listing them.
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen.clone(), Fault::None).await;
    let mut it = engine(port, tempfile::tempdir().unwrap()).await;
    let cancel = CancellationToken::new();

    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    it.engine
        .fetch_bodies(&inbox(), &cancel, now(), 100)
        .await
        .unwrap();

    let seen = seen.lock().unwrap();
    let fetches: Vec<&String> = seen
        .commands
        .iter()
        .filter(|c| c.to_uppercase().starts_with("UID FETCH"))
        .collect();
    assert!(!fetches.is_empty(), "nothing was fetched");
    for fetch in &fetches {
        let upper = fetch.to_uppercase();
        assert!(
            !upper.contains("BODY[") || upper.contains("BODY.PEEK["),
            "a non-peeking fetch would set \\Seen: {fetch}"
        );
    }
    // And the mailbox was opened read-only for the survey.
    assert!(
        seen.commands
            .iter()
            .any(|c| c.to_uppercase().starts_with("EXAMINE")),
        "the survey should EXAMINE, not SELECT: {:?}",
        seen.commands
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_literal_body_survives_a_line_that_looks_like_a_tagged_response() {
    // The second message's body contains "A1 OK not really". A parser that scans for a tagged
    // response instead of honouring the literal's byte count truncates the message there.
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen, Fault::None).await;
    let mut it = engine(port, tempfile::tempdir().unwrap()).await;
    let cancel = CancellationToken::new();

    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    it.engine
        .fetch_bodies(&inbox(), &cancel, now(), 100)
        .await
        .unwrap();

    let page = listed(&it.store, 50).await;
    let mut found = false;
    for summary in page {
        let thread = thread_held(&it.store, summary.id).await;
        for id in thread.messages {
            let message = message_held(&it.store, id).await.unwrap();
            if let Body::Present { raw, .. } = message.body {
                let bytes = in_read!(it.store, |reader| mail_store::blob::get(&mut reader, &raw)
                    .await
                    .unwrap()
                    .expect("the raw message is stored"));
                let text = String::from_utf8_lossy(&bytes);
                if text.contains("looks like a tag") {
                    // Exact bytes, not `contains`. This asserted only that the tag-shaped line
                    // survived, and it did — while the `)` closing the FETCH response was being
                    // appended to every message fetched over IMAP. A substring assertion cannot
                    // see something *added*, which is how that shipped.
                    let expected = maildrop()
                        .into_iter()
                        .find(|(uid, _)| *uid == 102)
                        .map(|(_, raw)| raw)
                        .expect("the fixture has uid 102");
                    assert_eq!(
                        text, expected,
                        "the stored message is not byte-for-byte what the server sent"
                    );
                    found = true;
                }
            }
        }
    }
    assert!(found, "the message with the tag-shaped body never arrived");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killing_the_app_mid_sync_and_restarting_produces_no_duplicates() {
    // Needs no credentials to answer. The server drops
    // the connection in the middle of a body literal, exactly as a lost network does; the engine
    // is rebuilt against the same database, and the mailbox must contain each message once.
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen, Fault::DropDuringFetch).await;
    let dir = tempfile::tempdir().unwrap();

    let after_crash = {
        let mut it = engine(port, dir).await;
        let cancel = CancellationToken::new();
        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "this one dies partway through. A failure here is the expected outcome, not a problem"
        )]
        let _ = it.engine.fetch_bodies(&inbox(), &cancel, now(), 100).await;
        let seen_now = count(&it.store).await;
        // Hand the directory back so the restart opens the same database.
        (seen_now, it._dir)
    };
    let (before, dir) = after_crash;
    assert!(before > 0, "the first pass stored nothing to duplicate");

    // Restart: a new engine, a new connection, the same database on disk.
    let mut it = engine(port, dir).await;
    let cancel = CancellationToken::new();
    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    it.engine
        .fetch_bodies(&inbox(), &cancel, now(), 100)
        .await
        .expect("the second pass completes");

    assert_eq!(
        count(&it.store).await,
        2,
        "restarting after a mid-sync death duplicated messages"
    );
}

/// A CONDSTORE server gets a `CHANGEDSINCE` sweep after the first pass, and any other server
/// never does.
///
/// The whole chain, which had three links and was missing two: the SELECT response carries
/// HIGHESTMODSEQ, the ingest records it in the cursor, `sync_state` keeps it, and the next flags
/// sweep reads it back and asks only for what changed. Until this test the cursor was written by
/// every sync and read by nothing, so the sweep refetched every flag for ever.
///
/// CHANGEDSINCE to a server that does not advertise CONDSTORE is a protocol error, not a graceful
/// degradation — so the capability gate has to hold even though the cursor is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_condstore_server_gets_a_changedsince_sweep_after_the_first_pass() {
    for (condstore, asks_what_changed) in [(Condstore::Supported, true), (Condstore::Absent, false)]
    {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _validity) = serve(seen.clone(), Fault::None).await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps_with(condstore)).await;
        let cancel = CancellationToken::new();

        // First pass: nothing is known, so this must be a full sweep.
        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();

        // The cursor carries what the server said, whether or not the capability lets it be used.
        match inbox_cursor(&it.store).await {
            Some(SyncCursor::Imap {
                modseq,
                uidvalidity,
                ..
            }) => {
                assert_eq!(modseq, Some(7788), "HIGHESTMODSEQ was not recorded");
                assert_eq!(uidvalidity, 42);
            }
            other => panic!("no usable cursor after a sync: {other:?}"),
        }

        seen.lock().unwrap().commands.clear();
        it.engine
            .sweep(&inbox(), &cancel, now())
            .await
            .expect("a sweep");

        let seen = seen.lock().unwrap();
        let sent = |what: &str| {
            seen.commands
                .iter()
                .any(|c| c.to_uppercase().contains(what))
        };
        if asks_what_changed {
            assert!(
                sent("CHANGEDSINCE 7788"),
                "the sweep refetched every flag instead of asking what changed: {:?}",
                seen.commands
            );
        } else {
            assert!(
                !sent("CHANGEDSINCE"),
                "CHANGEDSINCE sent to a server that never offered CONDSTORE: {:?}",
                seen.commands
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mailbox_recreated_on_the_server_invalidates_the_uids_we_stored() {
    // UIDVALIDITY reset handling. The store's `UidValidity::Reset` drops every `remote_map` row
    // for the mailbox, and fires only if the backend reports the change.
    //
    // A server that restores a mailbox from backup, migrates it, or has a folder deleted and
    // remade with the same name MUST change UIDVALIDITY. Every UID we hold then names a
    // different message, or none. Keeping them is not a stale cache: it is marking the wrong
    // mail read and attaching bodies to the wrong headers.
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, validity) = serve(seen, Fault::None).await;
    let dir = tempfile::tempdir().unwrap();
    let cancel = CancellationToken::new();

    let held;
    let dir = {
        let mut it = engine(port, dir).await;
        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        assert_eq!(
            remote_rows(&it.store).await,
            2,
            "the first sync mapped both UIDs"
        );
        held = seed::message_ids(&it.store, &acct_account()).await;
        it._dir
    };

    // The mailbox is recreated on the server.
    validity.store(99, Ordering::SeqCst);

    let mut it = engine(port, dir).await;
    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();

    match inbox_cursor(&it.store).await {
        Some(SyncCursor::Imap { uidvalidity, .. }) => assert_eq!(uidvalidity, 99),
        other => panic!("{other:?}"),
    }
    // The old rows are gone and the mailbox has been mapped afresh, rather than two generations
    // of UID sitting on top of each other.
    assert_eq!(
        remote_rows(&it.store).await,
        2,
        "stale remote_map rows survived a UIDVALIDITY change"
    );
    // The same messages, matched by their keys: what is kept only here (a snooze, a pin, a
    // reminder, notes) hangs off them.
    assert_eq!(seed::message_ids(&it.store, &acct_account()).await, held);
}

/// How many `remote_map` rows exist, which is what a reset clears.
async fn remote_rows(store: &Store) -> u64 {
    seed::count(store, seed::Table::RemoteImap).await
}

/// A sweep removes what was deleted on another device, and nothing that is still there.
///
/// Without QRESYNC it is the third of the three sync intervals: Gmail has no QRESYNC and IDLE
/// reports new mail only, so the full listing diffed against `remote_map` is the only way to
/// learn that something was deleted elsewhere — RFC 7162 says as much outright. `Job::Listing`
/// used to share the envelope arm, which parses FETCH responses. `UID SEARCH` answers
/// `* SEARCH 101 102`, so nothing parsed, `gone` was always empty, and every sweep concluded that
/// nothing had disappeared.
///
/// With QRESYNC the server names what was expunged: one `SELECT`, and no listing to diff.
///
/// The dangerous direction is the other one. `gone` drives deletion, so a listing this code fails
/// to parse must never read as "the mailbox is empty", and a resync that lists nothing, or a
/// vanished range covering UIDs never held, removes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_removes_what_was_deleted_elsewhere_and_nothing_else() {
    for (condstore, deleted) in [
        (Condstore::Absent, true),
        (Condstore::Absent, false),
        (Condstore::Qresync, true),
        (Condstore::Qresync, false),
    ] {
        let case = format!("{condstore:?}, deleted: {deleted}");
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _validity, present) = serve_full(seen.clone(), Fault::None).await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps_with(condstore)).await;
        let cancel = CancellationToken::new();

        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        assert_eq!(count(&it.store).await, 2, "both messages arrived: {case}");

        if deleted {
            // One is deleted on another device.
            present.store(1, Ordering::SeqCst);
        }
        seen.lock().unwrap().commands.clear();
        // The expunge interval is the longest of the three, so a sweep at `now()` would not be
        // due.
        let later = now() + jiff::SignedDuration::from_hours(2);
        it.engine.sweep(&inbox(), &cancel, later).await.unwrap();

        assert_eq!(
            count(&it.store).await,
            if deleted { 1 } else { 2 },
            "a sweep kept deleted mail or deleted live mail: {case}"
        );
        if condstore == Condstore::Qresync && deleted {
            let commands = seen.lock().unwrap().commands.clone();
            assert!(
                commands.iter().any(|c| c == "ENABLE QRESYNC"),
                "{commands:?}"
            );
            assert!(
                commands
                    .iter()
                    .any(|c| c == "EXAMINE \"INBOX\" (QRESYNC (42 7788))"),
                "{commands:?}"
            );
            assert!(
                !commands.iter().any(|c| c.starts_with("UID SEARCH")),
                "a QRESYNC server was still asked to list every UID: {commands:?}"
            );
        }
    }
}

/// The app is closed while the server is still working out what it holds. What has been heard by
/// then is nothing, and nothing is what an emptied mailbox answers too: taken for an answer, it
/// would let go of every message in the folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_stopped_before_its_answer_removes_nothing_and_is_made_again() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen.clone(), Fault::SilentOnce("UID SEARCH")).await;
    let absent = caps_with(Condstore::Absent);
    let mut it = engine_with(port, tempfile::tempdir().unwrap(), absent).await;
    let cancel = CancellationToken::new();
    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();

    let searches = || {
        let seen = seen.lock().unwrap();
        let asked = seen.commands.iter().filter(|c| c.starts_with("UID SEARCH"));
        asked.count()
    };
    let later = now() + jiff::SignedDuration::from_hours(2);
    let closing = async {
        while searches() == 0 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    };
    let folder = inbox();
    let (swept, ()) = tokio::join!(it.engine.sweep(&folder, &cancel, later), closing);
    swept.unwrap();
    assert_eq!(remote_rows(&it.store).await, 2, "the folder was let go of");

    let cancel = CancellationToken::new();
    it.engine.sweep(&folder, &cancel, later).await.unwrap();
    assert_eq!(searches(), 2, "a sweep that was stopped was taken for made");
    assert_eq!(remote_rows(&it.store).await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_is_not_repeated_by_the_next_pass_before_it_is_due() {
    // The engine is built afresh for every pass, so the schedule has to live in the store: the
    // engine's own memory of when it last swept was always empty, and every pass listed every
    // flag and every UID in every mailbox.
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity, _present) = serve_full(seen.clone(), Fault::None).await;
    let mut it = engine_with(
        port,
        tempfile::tempdir().unwrap(),
        caps_with(Condstore::Absent),
    )
    .await;
    let cancel = CancellationToken::new();
    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();

    let swept_on_a_fresh_engine = |at: jiff::Timestamp| {
        let store = it.store.clone();
        let seen = seen.clone();
        async move {
            let mut engine = engine_over(port, store, caps_with(Condstore::Absent));
            let cancel = CancellationToken::new();
            seen.lock().unwrap().commands.clear();
            engine.sweep(&inbox(), &cancel, at).await.unwrap();
            let commands = seen.lock().unwrap().commands.clone();
            let flags = commands.iter().any(|c| c.starts_with("UID FETCH 1:*"));
            let expunges = commands.iter().any(|c| c.starts_with("UID SEARCH"));
            (flags, expunges)
        }
    };

    let start = now() + jiff::SignedDuration::from_hours(2);
    let seconds = |n| jiff::SignedDuration::from_secs(n);
    assert_eq!(
        swept_on_a_fresh_engine(start).await,
        (true, true),
        "never swept"
    );
    assert_eq!(
        swept_on_a_fresh_engine(start + seconds(60)).await,
        (false, false),
        "a fresh engine swept again within the interval"
    );
    assert_eq!(
        swept_on_a_fresh_engine(start + seconds(121)).await,
        (true, false),
        "flags are due after 120 seconds, deletions are not"
    );
    assert_eq!(
        swept_on_a_fresh_engine(start + seconds(901)).await,
        (true, true),
        "deletions are due after 900 seconds"
    );
}

/// One pass as the schedule makes it: a fresh engine over `store`, a sync and then the sweep.
/// What the sync sent the server.
async fn a_pass(port: u16, store: &Arc<Store>, seen: &Shared, at: jiff::Timestamp) -> Vec<String> {
    let mut engine = engine_over(port, store.clone(), caps_with(Condstore::Absent));
    let cancel = CancellationToken::new();
    seen.lock().unwrap().commands.clear();
    engine.sync(&inbox(), &cancel, at, 200).await.unwrap();
    let sent = seen.lock().unwrap().commands.clone();
    engine.sweep(&inbox(), &cancel, at).await.unwrap();
    sent
}

/// The commands among `sent` that listed the mailbox's messages, whole or from a UID on.
fn surveys(sent: &[String]) -> Vec<&str> {
    sent.iter()
        .filter(|c| c.starts_with("UID FETCH") && c.contains("RFC822.SIZE"))
        .map(|c| c.split(' ').nth(2).unwrap_or(""))
        .collect()
}

fn later(seconds: i64) -> jiff::Timestamp {
    now() + jiff::SignedDuration::from_secs(seconds)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_asks_only_for_what_arrived_since_the_last_one() {
    // A whole listing on every pass was every UID and flag of every followed mailbox, however
    // large and however quiet. The first pass lists it all; the next, on a fresh engine over
    // the same store, asks from the UID the server will give next.
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity, _present) = serve_full(seen.clone(), Fault::None).await;
    let it = engine_with(
        port,
        tempfile::tempdir().unwrap(),
        caps_with(Condstore::Absent),
    )
    .await;

    let first = a_pass(port, &it.store, &seen, now()).await;
    assert_eq!(surveys(&first), ["1:*"], "the first pass lists everything");
    assert_eq!(count(&it.store).await, 2);

    let second = a_pass(port, &it.store, &seen, later(60)).await;
    assert_eq!(surveys(&second), ["103:*"], "the next asks from UIDNEXT");
    assert_eq!(
        count(&it.store).await,
        2,
        "nothing arrived and nothing was added"
    );
}

/// Gmail's listing gives each message's thread id, which is kept at its address before the message
/// is fetched. Knowing that much of an address is not holding its message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_that_brings_thread_ids_is_followed_by_the_messages() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _v) = serve(seen, Fault::None).await;
    let gmail = AccountCaps {
        threads: ServerThreads::ProviderId,
        ..caps()
    };
    let mut it = engine_with(port, tempfile::tempdir().unwrap(), gmail).await;
    let cancel = CancellationToken::new();

    let report = it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();

    assert_eq!(report.headers_fetched, maildrop().len());
    assert_eq!(count(&it.store).await, maildrop().len() as u64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_delivered_between_passes_arrives_on_the_incremental_one() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity, present) = serve_full(seen.clone(), Fault::None).await;
    present.store(1, Ordering::SeqCst);
    let it = engine_with(
        port,
        tempfile::tempdir().unwrap(),
        caps_with(Condstore::Absent),
    )
    .await;
    a_pass(port, &it.store, &seen, now()).await;
    assert_eq!(count(&it.store).await, 1);

    present.store(2, Ordering::SeqCst);
    let second = a_pass(port, &it.store, &seen, later(60)).await;
    assert_eq!(surveys(&second), ["102:*"]);
    assert_eq!(count(&it.store).await, 2, "the new message did not arrive");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_uidvalidity_forces_a_whole_listing() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, validity, _present) = serve_full(seen.clone(), Fault::None).await;
    let it = engine_with(
        port,
        tempfile::tempdir().unwrap(),
        caps_with(Condstore::Absent),
    )
    .await;
    a_pass(port, &it.store, &seen, now()).await;

    validity.store(99, Ordering::SeqCst);
    let second = a_pass(port, &it.store, &seen, later(60)).await;
    // Asked from where the old numbering ended, found it meant nothing, and listed it all.
    assert_eq!(surveys(&second), ["103:*", "1:*"]);
    assert_eq!(remote_rows(&it.store).await, 2);
    assert_eq!(count(&it.store).await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_whole_listing_is_made_again_when_the_deletions_sweep_is_due() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity, _present) = serve_full(seen.clone(), Fault::None).await;
    let it = engine_with(
        port,
        tempfile::tempdir().unwrap(),
        caps_with(Condstore::Absent),
    )
    .await;
    a_pass(port, &it.store, &seen, now()).await;

    let within = a_pass(port, &it.store, &seen, later(899)).await;
    assert_eq!(surveys(&within), ["103:*"]);
    let due = a_pass(port, &it.store, &seen, later(901)).await;
    assert_eq!(surveys(&due), ["1:*"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_cannot_be_read_is_not_asked_for_again_until_a_day_has_passed() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity, present) = serve_full(seen.clone(), Fault::Unreadable).await;
    present.store(3, Ordering::SeqCst);
    let it = engine_with(
        port,
        tempfile::tempdir().unwrap(),
        caps_with(Condstore::Absent),
    )
    .await;
    let asked_for_headers = |sent: &[String]| sent.iter().any(|c| c.contains("BODY.PEEK[HEADER]"));

    let first = a_pass(port, &it.store, &seen, now()).await;
    assert!(asked_for_headers(&first));
    assert_eq!(count(&it.store).await, 2, "the third is not a message");

    // A whole listing, and the unreadable one is on it, but it is not asked for.
    let second = a_pass(port, &it.store, &seen, later(901)).await;
    assert_eq!(surveys(&second), ["1:*"]);
    assert!(
        !asked_for_headers(&second),
        "an unreadable message was asked for again: {second:?}"
    );

    let third = a_pass(port, &it.store, &seen, later(86_401 + 901)).await;
    assert!(asked_for_headers(&third), "it is tried again after a day");
}

/// A user's action, all the way to the server and back.
///
/// The optimistic-apply and reconciliation rules are tested in `mail-store` against synthetic
/// `Ingest`s. This drives the same rules through the whole chain — `Op::apply`, the outbox,
/// `resolve_intent`, the backend, a real socket, `Settle`, and the next sync's reconciliation —
/// which is the only way to find a seam that lies between two correct halves.
mod round_trip {
    use super::*;

    /// Star the newest thread locally, exactly as the window does.
    async fn star(store: &Store, caps: &AccountCaps) -> ThreadId {
        act(store, caps, Op::SetStar(Star::Starred)).await
    }

    async fn is_starred(store: &Store, thread: ThreadId) -> bool {
        let mut starred = false;
        for held in thread_held(store, thread).await.messages {
            starred |= message_held(store, held)
                .await
                .is_some_and(|m| m.star == Star::Starred);
        }
        starred
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn starring_reaches_the_server_and_survives_the_next_sync() {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _validity, _present, flags) = serve_flags(seen.clone(), Fault::None).await;
        let mut it = engine(port, tempfile::tempdir().unwrap()).await;
        let cancel = CancellationToken::new();

        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        let thread = star(&it.store, &caps()).await;
        assert!(is_starred(&it.store, thread).await, "the optimistic apply");

        // The outbox carries it to the server.
        let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
        assert_eq!(report.outbox_settled, 1, "{report:?}");
        assert!(
            flags
                .lock()
                .unwrap()
                .values()
                .any(|f| f.iter().any(|flag| flag == "\\Flagged")),
            "the server was never told: {:?}",
            seen.lock().unwrap().commands
        );

        // And the next sync, which now hears \Flagged back, leaves it starred.
        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        assert!(
            is_starred(&it.store, thread).await,
            "server truth un-starred what the user starred"
        );
    }

    /// A flag's colour, on a server that keeps keywords: Orange is stored as Apple Mail stores
    /// it, read back as orange, and a colour another client set is read as its colour.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_flag_colour_is_stored_as_keywords_and_read_back_from_them() {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _validity, _present, flags) = serve_flags(seen.clone(), Fault::None).await;
        let keywords = AccountCaps {
            labels: ServerLabels::Keywords,
            ..caps()
        };
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), keywords.clone()).await;
        let cancel = CancellationToken::new();
        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();

        let thread = act(&it.store, &keywords, Op::Flag(Hue::Orange)).await;
        let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
        assert_eq!(report.outbox_settled, 1, "{report:?}");
        let stores: Vec<String> = seen
            .lock()
            .unwrap()
            .commands
            .iter()
            .filter(|c| c.to_uppercase().starts_with("UID STORE"))
            .cloned()
            .collect();
        assert_eq!(
            stores,
            [
                "UID STORE 102 +FLAGS (\\Flagged $MailFlagBit0)",
                "UID STORE 102 -FLAGS ($MailFlagBit1 $MailFlagBit2)",
            ]
        );

        // The next sync reads the keywords back: still orange, not a red flag.
        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        assert_eq!(
            thread_held(&it.store, thread).await.summary.flag,
            Hue::Orange
        );

        // Another client flags the other message blue.
        flags.lock().unwrap().insert(
            101,
            vec![
                "\\Seen".to_owned(),
                "\\Flagged".to_owned(),
                "$MailFlagBit2".to_owned(),
            ],
        );
        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        let blue = listed(&it.store, 10)
            .await
            .into_iter()
            .find(|t| t.id != thread)
            .expect("the other conversation");
        assert_eq!((blue.star, blue.flag), (Star::Starred, Hue::Blue));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_star_not_yet_sent_survives_server_truth_that_contradicts_it() {
        // The reconciliation rule, over a socket. The user stars a message; the outbox has not
        // drained yet; a sync arrives carrying the server's older opinion. Writing that opinion
        // straight in is how a star flips back under the user's cursor one poll after they set
        // it — the bug the whole pending_changes mechanism exists to prevent.
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _validity, _present, _flags) = serve_flags(seen, Fault::None).await;
        let mut it = engine(port, tempfile::tempdir().unwrap()).await;
        let cancel = CancellationToken::new();

        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        let thread = star(&it.store, &caps()).await;

        // No drain. The server still says unstarred.
        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();

        assert!(
            is_starred(&it.store, thread).await,
            "an undelivered local change was overwritten by server truth"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_settled_change_stops_being_re_layered() {
        // The other half: once the server agrees, the pending row must go. A pending change that
        // outlived its confirmation would re-apply itself over every future ingest, so the user
        // could never un-star the message again.
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _validity, _present, _flags) = serve_flags(seen, Fault::None).await;
        let mut it = engine(port, tempfile::tempdir().unwrap()).await;
        let cancel = CancellationToken::new();

        it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
        star(&it.store, &caps()).await;
        it.engine.drain_outbox(&cancel, now()).await.unwrap();

        let pending = seed::count(&it.store, seed::Table::PendingChange).await;
        assert_eq!(pending, 0, "a confirmed change is still pending");

        let queued = due(&it.store).await;
        assert!(queued.is_empty(), "a settled operation is still queued");
    }
}

/// Archiving, and what may be removed while doing it.
///
/// `\Deleted` + `EXPUNGE` only for an original already copied, on a server without `MOVE`: a
/// message is never removed before it is somewhere else.
mod archiving {
    use super::*;

    fn caps_archiving(move_ext: MoveExt) -> AccountCaps {
        AccountCaps {
            archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
            move_ext,
            ..caps()
        }
    }

    /// Archive the newest thread, exactly as the window does.
    async fn archive(it: &mut Fixture, caps: &AccountCaps, cancel: &CancellationToken) {
        act(&it.store, caps, Op::Archive).await;
        it.engine.drain_outbox(cancel, now()).await.unwrap();
    }

    fn commands(seen: &Shared) -> Vec<String> {
        seen.lock().unwrap().commands.clone()
    }

    /// A server with MOVE gets `UID MOVE`; one without it gets `UID COPY`, never a MOVE, and then
    /// the original is taken out of the inbox.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn archiving_moves_where_the_server_can_and_copies_where_it_cannot() {
        for (move_ext, sent_as) in [
            (MoveExt::Supported, "UID MOVE"),
            (MoveExt::Absent, "UID COPY"),
        ] {
            let seen: Shared = Arc::new(Mutex::new(Seen::default()));
            let (port, _v, _p, _f) = serve_flags(seen.clone(), Fault::None).await;
            let mut it =
                engine_with(port, tempfile::tempdir().unwrap(), caps_archiving(move_ext)).await;
            let cancel = CancellationToken::new();

            it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
            seen.lock().unwrap().commands.clear();
            archive(&mut it, &caps_archiving(move_ext), &cancel).await;

            let sent = commands(&seen);
            let any = |what: &str| sent.iter().any(|c| c.to_uppercase().starts_with(what));
            assert!(
                any(sent_as),
                "{move_ext:?} was not sent {sent_as}: {sent:?}"
            );
            if move_ext == MoveExt::Absent {
                assert!(
                    !any("UID MOVE"),
                    "MOVE was sent to a server that never offered it: {sent:?}"
                );
                assert!(
                    any("UID EXPUNGE"),
                    "the original stays in the inbox: {sent:?}"
                );
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nothing_this_client_sends_can_destroy_mail() {
        // The property, asserted over every command of a full working session rather than of one
        // operation: sync, archive with MOVE, archive without it, flags, sweep. A message is marked
        // `\Deleted` or expunged only when it has just been copied, and no other with it.
        for move_ext in [MoveExt::Supported, MoveExt::Absent] {
            let seen: Shared = Arc::new(Mutex::new(Seen::default()));
            let (port, _v, _p, _f) = serve_flags(seen.clone(), Fault::None).await;
            let caps = caps_archiving(move_ext);
            let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps.clone()).await;
            let cancel = CancellationToken::new();

            it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
            archive(&mut it, &caps, &cancel).await;
            let later = now() + jiff::SignedDuration::from_hours(2);
            it.engine.sweep(&inbox(), &cancel, later).await.unwrap();

            let mut copied = None;
            for command in commands(&seen) {
                let upper = command.to_uppercase();
                if let Some(rest) = upper.strip_prefix("UID COPY ") {
                    copied = rest.split(' ').next().map(str::to_owned);
                }
                if let Some(set) = &copied
                    && (upper == format!("UID STORE {set} +FLAGS.SILENT (\\DELETED)")
                        || upper == format!("UID EXPUNGE {set}"))
                {
                    continue;
                }
                // One backslash, not two. This read `"\\\\DELETED"` until the APPEND tests
                // showed the same over-escaping elsewhere — two literal backslashes, which no
                // command contains, so the assertion could never fire. A safety check that
                // cannot fail is not a safety check.
                assert!(
                    !upper.contains("\\DELETED") || upper.contains(" -FLAGS"),
                    "a \\Deleted flag was sent: {command}"
                );
                assert!(
                    !upper.starts_with("EXPUNGE") && !upper.starts_with("UID EXPUNGE"),
                    "an EXPUNGE was sent: {command}"
                );
            }
        }
    }
}

/// Capabilities, which were stored once as a guess and never checked against the server.
mod discovery {
    use super::*;

    async fn stored_caps(store: &Store) -> AccountCaps {
        in_read!(store, |reader| mail_store::account::caps(
            &mut reader,
            &acct_account()
        )
        .await
        .expect("stored capabilities decode")
        .expect("capabilities were written"))
    }

    /// An engine whose stored capabilities claim the server supports nothing.
    async fn pessimistic(port: u16) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let it = engine_with(port, dir, caps()).await;
        let observed = AccountCaps {
            observed_at: now() - jiff::SignedDuration::from_hours(24 * 7),
            ..caps()
        };
        in_write!(it.store, |write| mail_store::account::put_caps(
            &mut write,
            &acct_account(),
            &observed
        )
        .await
        .unwrap());
        it
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn asking_the_server_replaces_the_guess() {
        // The fake server advertises CONDSTORE-less IMAP4rev1 plus UIDPLUS and MOVE. The stored
        // expectation says MOVE is absent, and nothing would ever have corrected it.
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _v, _p, _f) = serve_flags(seen.clone(), Fault::None).await;
        let mut it = pessimistic(port).await;
        let cancel = CancellationToken::new();

        assert_eq!(caps().move_ext, MoveExt::Absent, "precondition: the guess");

        let found = it.engine.refresh_caps(&cancel).await.unwrap();
        assert_eq!(
            found.move_ext,
            MoveExt::Supported,
            "MOVE was advertised and not noticed: {:?}",
            seen.lock().unwrap().commands
        );
        // And written down, so a restart does not go back to guessing.
        let stored = stored_caps(&it.store).await;
        assert_eq!(stored.move_ext, MoveExt::Supported);
        // With when it was asked, or every pass would ask again.
        assert!(
            !it.engine.caps_are_stale(jiff::Timestamp::now()),
            "still stale after asking: {}",
            stored.observed_at
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn capabilities_are_asked_for_after_authenticating() {
        // Gmail's pre-auth list omits CONDSTORE, MOVE and X-GM-EXT-1. Believing the first answer
        // reports a far less capable server than it is, so the walk asks twice and keeps the
        // later reply.
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _v, _p, _f) = serve_flags(seen.clone(), Fault::None).await;
        let mut it = pessimistic(port).await;
        let cancel = CancellationToken::new();

        it.engine.refresh_caps(&cancel).await.unwrap();

        let sent = seen.lock().unwrap().commands.clone();
        let login = sent.iter().position(|c| c == "LOGIN").expect("logged in");
        let after = sent
            .iter()
            .skip(login)
            .filter(|c| c.to_uppercase().starts_with("CAPABILITY"))
            .count();
        assert!(
            after >= 1,
            "capabilities were never asked for after authenticating: {sent:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_special_use_folders_are_discovered() {
        // The server's LIST reply marks Sent with \Sent. Without this walk FolderRoles stayed
        // empty for every account, so archiving and filing targeted a path nobody confirmed.
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _v, _p, _f) = serve_flags(seen, Fault::None).await;
        let mut it = pessimistic(port).await;
        let cancel = CancellationToken::new();

        let found = it.engine.refresh_caps(&cancel).await.unwrap();
        assert!(
            found
                .folders
                .0
                .iter()
                .any(|(path, role)| path == "Sent" && *role == MailboxRole::Sent),
            "the \\Sent folder was not recognised: {:?}",
            found.folders
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn capabilities_are_fresh_when_read_and_stale_two_days_on() {
        // A pass asks again only for stale ones: asking every time would be a wasted round trip.
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _v, _p, _f) = serve_flags(seen, Fault::None).await;
        let it = engine_with(port, tempfile::tempdir().unwrap(), caps()).await;

        // `caps()` is observed at `now()`, so nothing is stale.
        assert!(!it.engine.caps_are_stale(now()));
        assert!(
            it.engine
                .caps_are_stale(now() + jiff::SignedDuration::from_hours(24 * 2))
        );
    }
}

/// Waiting for the server to say something, which nothing had ever asked it to do.
///
/// `Ask::Watch` and `Told::Woken` were both implemented and neither was reachable:
/// no caller sent the op, no handler matched the outcome. So IDLE was never used on any server
/// that offered it, and new mail appeared only when something ran a sync — up to a full poll
/// interval after it arrived.
mod watching {
    use super::*;

    fn caps_idle() -> AccountCaps {
        AccountCaps {
            watch: WatchMode::Idle,
            ..caps()
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_offering_idle_is_waited_on() {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _v, _p, _f) = serve_flags(seen.clone(), Fault::None).await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps_idle()).await;
        let cancel = CancellationToken::new();

        // Bounded, because the failure this guards is a wait that never ends: with the news
        // check removed the session parks for ever, and a test that hangs blocks a run instead
        // of reporting. Five seconds is far longer than a loopback round trip.
        let woken = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            it.engine.watch(&inbox(), &cancel),
        )
        .await
        .expect("IDLE never ended: the server signalled and the session kept parking")
        .unwrap();
        assert!(woken, "the server signalled and nothing noticed");

        let sent = seen.lock().unwrap().commands.clone();
        assert!(
            sent.iter().any(|c| c.to_uppercase().starts_with("IDLE")),
            "IDLE was never sent: {sent:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_without_idle_says_so_rather_than_sleeping() {
        // `WatchMode::Poll` is not a worse kind of watching, it is the absence of watching.
        // Sleeping in here to imitate it would hide that from whoever schedules around it.
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _v, _p, _f) = serve_flags(seen.clone(), Fault::None).await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps()).await;
        let cancel = CancellationToken::new();

        assert!(
            matches!(caps().watch, WatchMode::Poll { .. }),
            "precondition"
        );
        let woken = it.engine.watch(&inbox(), &cancel).await.unwrap();
        assert!(!woken, "a polling account claimed to have been woken");
        assert!(
            seen.lock().unwrap().commands.is_empty(),
            "a connection was opened for a server with no IDLE"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_parked_watch_can_be_cancelled() {
        // The reason `IoReady::Interrupt` exists. An IDLE with no traffic parks for as long as
        // the server allows, so without a way in from outside, quitting would block on a socket
        // that is behaving perfectly. This server never speaks, which is the parking case.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "the fake server's client may have hung up first"
                    )]
                    let _ = sock
                        .write_all(b"* OK [CAPABILITY IMAP4rev1] ready\r\n")
                        .await;
                    // Answer the login and the select, then go quiet for ever.
                    let mut buf = [0u8; 4096];
                    let mut replied = 0;
                    while let Ok(n) = sock.read(&mut buf).await {
                        if n == 0 {
                            return;
                        }
                        replied += 1;
                        let reply = match replied {
                            1 => "a001 OK logged in\r\n".to_owned(),
                            2 => "* 2 EXISTS\r\na002 OK [READ-ONLY] done\r\n".to_owned(),
                            // IDLE: acknowledge, then never speak again.
                            _ => "+ idling\r\n".to_owned(),
                        };
                        if sock.write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });

        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps_idle()).await;
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            stop.cancel();
        });

        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            it.engine.watch(&inbox(), &cancel),
        )
        .await;
        assert!(
            outcome.is_ok(),
            "a parked IDLE ignored the interrupt and had to be timed out"
        );
    }
}

/// Uploading a message, through the outbox. A draft's copy in Drafts is `server_drafts.rs`'s.
mod appending {
    use super::*;

    /// An import's upload: queued in the outbox, sent by the drain with its own flags and date,
    /// and kept here at the address `APPENDUID` gave it, so a second import finds it held.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_queued_upload_is_sent_and_kept_at_the_address_the_server_gave() {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let (port, _v, _p, _f, appended) = serve_appending(seen.clone(), Fault::None).await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps()).await;
        let cancel = CancellationToken::new();

        const IMPORTED: &[u8] = b"From: old@example.test\r\n\
Message-ID: <imported-1@example.test>\r\n\
Subject: from the archive\r\n\
\r\n\
kept for years\r\n";
        let raw = in_write!(it.store, |write| mail_store::blob::put(
            &mut write, IMPORTED
        )
        .await
        .unwrap());
        let mailbox = MailboxRef {
            account: acct_account(),
            path: "Archive".to_owned(),
        };
        in_write!(it.store, |write| mail_core::write::enqueue(
            &mut write,
            &acct_account(),
            RemoteIntent::Append {
                mailbox: mailbox.clone(),
                flags: vec![SystemFlag::Seen],
                date: Some(Timestamp::from_second(1_600_000_000).unwrap()),
                raw,
            },
            &Patch {
                id: ChangeId::generate(),
                changes: vec![],
            },
            None,
            now(),
        )
        .await
        .unwrap()
        .expect("queued"));

        let report = it.engine.drain_outbox(&cancel, now()).await.unwrap();
        assert_eq!(report.appended, 1, "{report:?}");
        assert_eq!(appended.lock().unwrap()[0].as_bytes(), IMPORTED);
        let line = seen
            .lock()
            .unwrap()
            .commands
            .iter()
            .find(|c| c.to_uppercase().starts_with("APPEND"))
            .cloned()
            .expect("an APPEND was sent");
        assert!(line.contains("(\\Seen)"), "{line}");
        assert!(line.contains("\"13-Sep-2020 12:26:40 +0000\""), "{line}");

        let key =
            MessageKey::Rfc(mail_domain::RfcMessageId::parse("imported-1@example.test").unwrap());
        assert!(in_read!(it.store, |reader| mail_store::message::holds(
            &mut reader,
            &acct_account(),
            &key
        )
        .await
        .unwrap()));
        assert_eq!(
            in_read!(it.store, |reader| mail_store::remote::held_in(
                &mut reader,
                &mailbox
            )
            .await
            .unwrap()),
            vec![RemoteRef::Imap {
                mailbox: "Archive".to_owned(),
                uidvalidity: 42,
                uid: 103,
            }]
        );
        assert!(due(&it.store).await.is_empty());
    }
}

/// The first pass on an Exchange Online mailbox: every role at its own folder, the inbox found
/// under `Inbox`, and the inbox synced.
///
/// Its listing is where a folder called "/" came from: the roles were read from the text by
/// taking whatever stood between the last two quotes, which on `* LIST (\Drafts) "/" Drafts`
/// is the delimiter, and `Inbox` was no inbox because it was not `"INBOX"`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_exchange_listing_finds_every_role_and_the_first_pass_syncs_the_inbox() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen, Fault::Exchange).await;
    let mut it = engine(port, tempfile::tempdir().unwrap()).await;
    let cancel = CancellationToken::new();

    let caps = it
        .engine
        .refresh_caps(&cancel)
        .await
        .expect("an Exchange listing is a listing");
    for (role, path) in [
        (MailboxRole::Inbox, "INBOX"),
        (MailboxRole::Drafts, "Drafts"),
        (MailboxRole::Sent, "Sent Items"),
        (MailboxRole::Trash, "Deleted Items"),
        (MailboxRole::Spam, "Junk Email"),
    ] {
        assert_eq!(caps.folders.path(role), Some(path), "{:?}", caps.folders);
    }
    assert!(
        caps.folders.0.iter().all(|(path, _)| path != "/"),
        "the delimiter was taken for a folder: {:?}",
        caps.folders
    );

    let folders = folders_held(&it.store).await;
    let inbox_row = folders
        .iter()
        .find(|f| f.special == Some(SpecialUse::Inbox))
        .unwrap_or_else(|| panic!("no inbox among {folders:?}"));
    assert_eq!(
        inbox_row.path, "INBOX",
        "one inbox, under the name RFC 3501 gives it"
    );
    assert_eq!(inbox_row.subscription, Subscription::Subscribed);
    assert!(folders.iter().all(|f| f.path != "Inbox" && f.path != "/"));
    assert_eq!(
        folders
            .iter()
            .find(|f| f.path == "Calendar")
            .map(|f| f.holds),
        Some(Holds::FoldersOnly)
    );

    let report = it
        .engine
        .sync(&inbox(), &cancel, now(), 200)
        .await
        .expect("the inbox syncs");
    assert_eq!(report.headers_fetched, 2, "{report:?}");
    assert_eq!(count(&it.store).await, 2);
}

/// A listing with no inbox in it is said, plainly and typed, and not kept: kept, it read as an
/// account with no folders that nothing complained about. Not a refused sign-in either — the
/// sign-in worked, and asking for another would send the user round for nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_with_no_inbox_is_an_error_and_not_an_empty_account() {
    let seen: Shared = Arc::new(Mutex::new(Seen::default()));
    let (port, _validity) = serve(seen, Fault::NoFolders).await;
    let mut it = engine(port, tempfile::tempdir().unwrap()).await;
    let cancel = CancellationToken::new();

    let e = it
        .engine
        .refresh_caps(&cancel)
        .await
        .expect_err("no inbox is not a listing to keep");
    assert!(
        matches!(e, mail_core::runtime::RuntimeError::NoInbox),
        "{e}"
    );
    assert!(matches!(e.retry(), Retry::Fatal), "{:?}", e.retry());
    assert!(!e.retry().needs_person(), "{:?}", e.retry());
    assert!(e.to_string().contains("no Inbox"), "{e}");
    assert!(folders_held(&it.store).await.is_empty());

    let e = it
        .engine
        .refresh_folders(&cancel)
        .await
        .expect_err("the same listing, asked for on its own");
    assert!(
        matches!(e, mail_core::runtime::RuntimeError::NoInbox),
        "{e}"
    );
}

/// Hearing of more than the inbox (`NOTIFY`, RFC 5465), and compressing the connection that
/// listens (`COMPRESS DEFLATE`, RFC 4978), against a server on loopback that speaks both.
mod pushing {
    use super::*;
    use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress};
    use mail_core::runtime::imap::Notify;
    use tokio::net::TcpStream;

    /// What the scripted server has and does.
    #[derive(Clone, Copy)]
    struct Script {
        notify: bool,
        compress: bool,
        /// Whether its first compressed bytes go out in the same write as the `OK` that accepts
        /// `COMPRESS`.
        eager: bool,
        /// What it says a moment after IDLE begins.
        announce: &'static str,
    }

    #[derive(Default)]
    struct Heard {
        /// Every command line the client sent, as the server read it.
        commands: Vec<String>,
        /// Whether anything arrived compressed and inflated to a command.
        inflated: bool,
    }

    /// One connection: bytes in, with the inflating that `COMPRESS` turns on.
    struct Pipe {
        sock: TcpStream,
        deflate: Option<(Compress, Decompress)>,
        plain: Vec<u8>,
    }

    impl Pipe {
        async fn say(&mut self, text: &str) {
            let bytes = match &mut self.deflate {
                None => text.as_bytes().to_vec(),
                Some((out, _)) => {
                    let mut wire = Vec::with_capacity(text.len() + 64);
                    out.compress_vec(text.as_bytes(), &mut wire, FlushCompress::Sync)
                        .unwrap();
                    wire
                }
            };
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the fake server's client may have hung up first"
            )]
            let _ = self.sock.write_all(&bytes).await;
        }

        async fn line(&mut self) -> Option<String> {
            loop {
                if let Some(end) = self.plain.windows(2).position(|w| w == b"\r\n") {
                    let line: Vec<u8> = self.plain.drain(..end + 2).collect();
                    return Some(String::from_utf8_lossy(&line[..end]).into_owned());
                }
                let mut raw = [0u8; 4096];
                let n = self.sock.read(&mut raw).await.ok()?;
                if n == 0 {
                    return None;
                }
                match &mut self.deflate {
                    None => self.plain.extend_from_slice(&raw[..n]),
                    Some((_, inn)) => {
                        let mut out = Vec::with_capacity(n * 4 + 64);
                        inn.decompress_vec(&raw[..n], &mut out, FlushDecompress::Sync)
                            .unwrap();
                        self.plain.extend(out);
                    }
                }
            }
        }
    }

    async fn serve(script: Script) -> (u16, Arc<Mutex<Heard>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heard = Arc::new(Mutex::new(Heard::default()));
        let shared = heard.clone();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let heard = shared.clone();
                tokio::spawn(async move {
                    let mut pipe = Pipe {
                        sock,
                        deflate: None,
                        plain: Vec::new(),
                    };
                    let caps = format!(
                        "IMAP4rev1 IDLE{}{}",
                        if script.notify { " NOTIFY" } else { "" },
                        if script.compress {
                            " COMPRESS=DEFLATE"
                        } else {
                            ""
                        }
                    );
                    pipe.say(&format!("* OK [CAPABILITY {caps}] ready\r\n"))
                        .await;
                    let mut idle = None;
                    while let Some(line) = pipe.line().await {
                        {
                            let mut heard = heard.lock().unwrap();
                            heard.commands.push(line.clone());
                            heard.inflated |= pipe.deflate.is_some();
                        }
                        let (tag, rest) = line.split_once(' ').unwrap_or((&line, ""));
                        let tag = tag.to_owned();
                        let upper = rest.to_uppercase();
                        if tag.eq_ignore_ascii_case("DONE") {
                            if let Some(idle) = idle.take() {
                                pipe.say(&format!("{idle} OK idle done\r\n")).await;
                            }
                        } else if upper.starts_with("LOGIN") {
                            pipe.say(&format!("{tag} OK [CAPABILITY {caps}] in\r\n"))
                                .await;
                        } else if upper.starts_with("COMPRESS") {
                            let ok = format!("{tag} OK DEFLATE active\r\n");
                            if script.eager {
                                let mut out = Compress::new(Compression::default(), false);
                                let mut first = Vec::with_capacity(128);
                                out.compress_vec(
                                    b"* 0 EXISTS\r\n",
                                    &mut first,
                                    FlushCompress::Sync,
                                )
                                .unwrap();
                                let mut both = ok.into_bytes();
                                both.extend(first);
                                #[expect(
                                    clippy::let_underscore_must_use,
                                    reason = "the fake server's client may have hung up first"
                                )]
                                let _ = pipe.sock.write_all(&both).await;
                                pipe.deflate = Some((out, Decompress::new(false)));
                            } else {
                                pipe.say(&ok).await;
                                pipe.deflate = Some((
                                    Compress::new(Compression::default(), false),
                                    Decompress::new(false),
                                ));
                            }
                        } else if upper.starts_with("EXAMINE") || upper.starts_with("SELECT") {
                            pipe.say(&format!(
                                "* 0 EXISTS\r\n* OK [UIDVALIDITY 7] v\r\n* OK [UIDNEXT 1] n\r\n\
                                 {tag} OK [READ-ONLY] done\r\n"
                            ))
                            .await;
                        } else if upper.starts_with("IDLE") {
                            idle = Some(tag);
                            pipe.say("+ idling\r\n").await;
                            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                            pipe.say(script.announce).await;
                        } else if upper.starts_with("LOGOUT") {
                            pipe.say(&format!("* BYE\r\n{tag} OK done\r\n")).await;
                            return;
                        } else {
                            pipe.say(&format!("{tag} OK done\r\n")).await;
                        }
                    }
                });
            }
        });
        (port, heard)
    }

    fn caps_idle() -> AccountCaps {
        AccountCaps {
            watch: WatchMode::Idle,
            ..caps()
        }
    }

    fn lists() -> MailboxRef {
        MailboxRef {
            account: acct_account(),
            path: "Lists".to_owned(),
        }
    }

    const FIVE: std::time::Duration = std::time::Duration::from_secs(5);

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn another_folders_news_wakes_a_watch_through_notify() {
        let (port, heard) = serve(Script {
            notify: true,
            compress: false,
            eager: false,
            announce: "* STATUS \"Lists\" (UIDNEXT 9)\r\n",
        })
        .await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps_idle()).await;
        it.engine = it.engine.with_also(vec![lists()]);
        let cancel = CancellationToken::new();

        let woken = tokio::time::timeout(FIVE, it.engine.watch(&inbox(), &cancel))
            .await
            .expect("the STATUS did not end the idle")
            .unwrap();
        assert!(woken);
        assert_eq!(it.engine.notifies(), Notify::Works);
        let sent = heard.lock().unwrap().commands.clone();
        assert!(
            sent.iter()
                .any(|c| c.contains("NOTIFY SET") && c.contains("\"Lists\"")),
            "{sent:?}"
        );
        assert!(
            sent.iter().any(|c| c.ends_with("NOTIFY NONE")),
            "the connection is left hearing of nothing: {sent:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_without_notify_leaves_the_other_folders_to_the_caller() {
        let (port, heard) = serve(Script {
            notify: false,
            compress: false,
            eager: false,
            announce: "* 1 EXISTS\r\n",
        })
        .await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps_idle()).await;
        it.engine = it.engine.with_also(vec![lists()]);
        let cancel = CancellationToken::new();
        assert_eq!(it.engine.notifies(), Notify::Unasked);

        let woken = tokio::time::timeout(FIVE, it.engine.watch(&inbox(), &cancel))
            .await
            .expect("the refusal ended nothing")
            .unwrap();
        assert!(!woken, "nothing was heard");
        assert_eq!(it.engine.notifies(), Notify::Absent);
        let sent = heard.lock().unwrap().commands.clone();
        assert!(
            !sent.iter().any(|c| c.contains("NOTIFY")),
            "NOTIFY was sent to a server without it: {sent:?}"
        );

        // Asked once: the next watch is the inbox alone, and idles.
        let woken = tokio::time::timeout(FIVE, it.engine.watch(&inbox(), &cancel))
            .await
            .expect("the inbox's own news did not end the idle")
            .unwrap();
        assert!(woken);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connection_the_server_compresses_still_carries_the_watch() {
        let (port, heard) = serve(Script {
            notify: false,
            compress: true,
            eager: false,
            announce: "* 3 EXISTS\r\n",
        })
        .await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps_idle()).await;
        let cancel = CancellationToken::new();

        let woken = tokio::time::timeout(FIVE, it.engine.watch(&inbox(), &cancel))
            .await
            .expect("the compressed idle never ended")
            .unwrap();
        assert!(woken, "the news came back compressed and was not read");
        let heard = heard.lock().unwrap();
        let at = |what: &str| heard.commands.iter().position(|c| c.contains(what));
        assert!(
            at("COMPRESS DEFLATE") < at("EXAMINE") && at("EXAMINE").is_some(),
            "{:?}",
            heard.commands
        );
        assert!(heard.inflated, "nothing after COMPRESS arrived compressed");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn compressed_bytes_in_the_read_that_accepts_compress_are_inflated() {
        let (port, heard) = serve(Script {
            notify: false,
            compress: true,
            eager: true,
            announce: "* 3 EXISTS\r\n",
        })
        .await;
        let mut it = engine_with(port, tempfile::tempdir().unwrap(), caps_idle()).await;
        let cancel = CancellationToken::new();

        let woken = tokio::time::timeout(FIVE, it.engine.watch(&inbox(), &cancel))
            .await
            .expect("the watch hung on bytes read with the OK")
            .unwrap();
        assert!(woken);
        assert!(heard.lock().unwrap().inflated);
    }
}
