//! The whole stack over a real socket: engine, drive loop, transport, session, backend,
//! assembly, store.
//!
//! Every other test in this workspace stops at one seam or another — a transcript replaces the
//! socket, or a constructed `Message` replaces the parser. This one replaces nothing except the
//! server's identity: a real `TcpListener` speaking real POP3 to the real client, with real
//! RFC 5322 messages going in and a real SQLite database coming out.
//!
//! It is not a substitute for connecting to a server someone else operates. What it does rule
//! out is every failure that lives between `AccountEngine::sync` and the wire, which until now
//! nothing exercised together.

use crate::fixture::{acct_account, inbox, now};
use mail_core::Store;
use mail_core::engine::AccountEngine;
use mail_core::fixtures::{in_read, seed};
use mail_core::read;
use mail_core::runtime::wanted::Wanted;
use mail_core::secrets::Credential;
use mail_core::secrets::SecretText;
use mail_domain::*;
use mail_proto::backend::{Authenticate, Pop3Backend};
use mail_proto::{Pop3Command, Pop3Session};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const PASSWORD: &str = "s3cr3t";

/// Three messages, deliberately awkward: one ordinary, one whose body contains a line starting
/// with a dot, and one with no `Message-ID` at all.
fn maildrop() -> Vec<(&'static str, String)> {
    vec![
        (
            "0000000166aaf64b",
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
            "0000000266aaf64b",
            "From: Bob <bob@example.test>\r\n\
             Subject: dotted\r\n\
             Message-ID: <second@example.test>\r\n\
             \r\n\
             Here is a line:\r\n\
             .a line beginning with a dot\r\n\
             and the end.\r\n"
                .to_owned(),
        ),
        (
            "0000000366aaf64b",
            "From: anon@example.test\r\n\
             Subject: no identity\r\n\
             \r\n\
             a message with no Message-ID, which is common in the wild\r\n"
                .to_owned(),
        ),
    ]
}

/// A POP3 server, speaking the real protocol on a real socket.
///
/// Only as much of RFC 1939 as the client uses — but the bytes are genuine, including
/// dot-stuffing on the way out, which is where a body containing a leading dot gets corrupted
/// if either side gets it wrong.
async fn serve() -> u16 {
    serve_full().await.0
}

/// The server, plus a handle to how many of the three messages it still admits to holding.
///
/// Dropping one is how a message deleted in webmail looks from here.
async fn serve_full() -> (u16, Present) {
    let (port, present, _) = serve_maildrop(maildrop()).await;
    (port, present)
}

/// A server holding `drop`, and the log of every `TOP` and `RETR` it is sent, in order.
async fn serve_maildrop(drop: Vec<(&'static str, String)>) -> (u16, Present, Heard) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let present: Present = Arc::new(std::sync::atomic::AtomicUsize::new(drop.len()));
    let heard = Heard::default();
    let (showing, hearing) = (present.clone(), heard.clone());
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(session(
                sock,
                showing.clone(),
                drop.clone(),
                hearing.clone(),
            ));
        }
    });
    (port, present, heard)
}

/// Fetch commands as the server received them: `"TOP 3"`, `"RETR 1"`.
type Heard = Arc<std::sync::Mutex<Vec<String>>>;

/// How many messages remain in the maildrop. One per server, not a `static`: these tests run in
/// parallel in one binary.
type Present = Arc<std::sync::atomic::AtomicUsize>;

async fn session(
    sock: tokio::net::TcpStream,
    present: Present,
    mut drop: Vec<(&'static str, String)>,
    heard: Heard,
) {
    let (read, mut write) = sock.into_split();
    let mut lines = BufReader::new(read).lines();
    drop.truncate(present.load(std::sync::atomic::Ordering::SeqCst));

    #[expect(
        clippy::let_underscore_must_use,
        reason = "the fake server's client may have hung up first"
    )]
    let _ = write.write_all(b"+OK POP3 server ready\r\n").await;

    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim_end().to_owned();
        let mut parts = line.split_whitespace();
        let verb = parts.next().unwrap_or("").to_ascii_uppercase();
        let arg = parts.next().unwrap_or("");

        let reply: String = match verb.as_str() {
            "CAPA" => "+OK\r\nTOP\r\nUIDL\r\nPIPELINING\r\nUSER\r\nSASL PLAIN\r\n.\r\n".to_owned(),
            "AUTH" | "USER" | "PASS" => "+OK\r\n".to_owned(),
            "STAT" => {
                let bytes: usize = drop.iter().map(|(_, m)| m.len()).sum();
                format!("+OK {} {bytes}\r\n", drop.len())
            }
            "UIDL" => {
                let mut out = String::from("+OK\r\n");
                for (i, (uidl, _)) in drop.iter().enumerate() {
                    out.push_str(&format!("{} {uidl}\r\n", i + 1));
                }
                out.push_str(".\r\n");
                out
            }
            "LIST" => {
                let mut out = String::from("+OK\r\n");
                for (i, (_, message)) in drop.iter().enumerate() {
                    out.push_str(&format!("{} {}\r\n", i + 1, message.len()));
                }
                out.push_str(".\r\n");
                out
            }
            "TOP" | "RETR" => {
                heard.lock().unwrap().push(format!("{verb} {arg}"));
                let index: usize = arg.parse().unwrap_or(0);
                match drop.get(index.wrapping_sub(1)) {
                    Some((_, message)) => {
                        // TOP n 0 is headers only; RETR is everything. Dot-stuff on the way out,
                        // which is the server's job and the thing the client must undo.
                        let body = if verb == "TOP" {
                            message.split("\r\n\r\n").next().unwrap_or("").to_owned() + "\r\n"
                        } else {
                            message.clone()
                        };
                        let stuffed: String = body
                            .split("\r\n")
                            .map(|l| {
                                if l.starts_with('.') {
                                    format!(".{l}")
                                } else {
                                    l.to_owned()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\r\n");
                        format!("+OK\r\n{stuffed}\r\n.\r\n")
                    }
                    None => "-ERR no such message\r\n".to_owned(),
                }
            }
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
}

/// The conversations `query` lists, as the window would read them at [`now`].
async fn threads(store: &Store, query: &Query) -> Page<ThreadSummary> {
    in_read!(store, |read| read::threads(&mut read, query, now())
        .await
        .unwrap())
}

/// How many messages of the account are held by their headers alone.
async fn unfetched(store: &Store) -> usize {
    in_read!(store, |read| mail_store::message::unfetched(
        &mut read,
        &acct_account(),
        None,
        10
    )
    .await
    .unwrap()
    .len())
}

fn plan(port: u16) -> AccountPlan {
    AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Pop3 {
            endpoint: Endpoint {
                host: "127.0.0.1".to_owned(),
                port,
                // Plaintext because this is loopback to a server in this process; TLS is
                // exercised by the transport's own tests and would only be testing rustls here.
                tls: Tls::Plaintext,
            },
            leave: LeaveOnServer::Keep,
        },
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 0,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::LocalPart,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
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
        // Measured: this server advertises both, and TOP is what keeps the pass non-destructive.
        top: Supported::Yes,
        pipelining: Supported::Yes,
        connections: ConnectionBudget { max: 1 },
        observed_at: now(),
    }
}

struct Fixture {
    store: Arc<Store>,
    engine: AccountEngine<Pop3Backend>,
    _dir: tempfile::TempDir,
}

/// An engine over the maildrop on `port`, with a store of its own.
async fn fixture(port: u16) -> Fixture {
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

    let backend = Pop3Backend::new(
        acct_account(),
        caps(),
        Box::new(|auth, commands| {
            let mut all = Vec::new();
            if auth == Authenticate::First {
                all.push(Pop3Command::AuthPlain);
            }
            all.extend(commands);
            Pop3Session::new("me", PASSWORD, all)
        }),
    );
    let engine = AccountEngine::new(
        acct_account(),
        plan(port),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_whole_sync_over_a_real_socket_lands_mail_in_the_store() {
    let port = serve().await;

    let Fixture {
        store,
        mut engine,
        _dir,
    } = fixture(port).await;
    let mailbox = inbox();
    let cancel = CancellationToken::new();

    // --- the header pass ----------------------------------------------------------------
    let headers = engine
        .sync(&mailbox, &cancel, now(), 50)
        .await
        .expect("a sync pass should succeed");
    assert_eq!(headers.headers_fetched, 3, "{:?}", headers.needs_attention);

    let query = |filter: Filter| Query {
        filter,
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: 50,
        },
    };

    let listed = threads(&store, &query(Filter::All)).await;
    assert_eq!(listed.items.len(), 3, "three messages should be listable");
    assert!(
        listed.items.iter().any(|t| t.subject == "lunch on friday"),
        "{:?}",
        listed.items.iter().map(|t| &t.subject).collect::<Vec<_>>()
    );

    // Listable from headers alone, with no body — the reason Body::Absent exists.
    assert_eq!(unfetched(&store).await, 3, "all three still need bodies");

    // --- the body pass ------------------------------------------------------------------
    let bodies = engine
        .fetch_bodies(&mailbox, &cancel, now(), 50)
        .await
        .expect("fetching bodies should succeed");
    assert_eq!(bodies.bodies_fetched, 3, "{:?}", bodies.needs_attention);
    assert_eq!(
        unfetched(&store).await,
        0,
        "nothing should still be missing a body"
    );

    // --- the body actually survived the wire --------------------------------------------
    let found = threads(
        &store,
        &query(Filter::Text(TextMatch::Contains("clock".into()))),
    )
    .await;
    assert_eq!(
        found.items.len(),
        1,
        "body text must reach the search index"
    );

    // Dot-stuffing: the server sent "..a line...", and the client must have removed exactly one
    // dot. Getting this wrong corrupts any message whose body has a line starting with a dot.
    let dotted = threads(
        &store,
        &query(Filter::Subject(TextMatch::Contains("dotted".into()))),
    )
    .await;
    let thread = in_read!(store, |read| read::thread(&mut read, dotted.items[0].id)
        .await
        .unwrap()
        .unwrap());
    let message = in_read!(store, |read| read::message(&mut read, thread.messages[0])
        .await
        .unwrap()
        .unwrap());
    let text = message.body.text().expect("the body was fetched");
    assert!(
        text.contains("\n.a line beginning with a dot"),
        "dot-stuffing was not undone correctly: {text:?}"
    );
    assert!(
        !text.contains("..a line"),
        "one dot too many survived: {text:?}"
    );

    // --- a second sync must not duplicate anything --------------------------------------
    engine
        .sync(&mailbox, &cancel, now(), 50)
        .await
        .expect("a second pass should succeed");
    let again = threads(&store, &query(Filter::All)).await;
    assert_eq!(
        again.items.len(),
        3,
        "re-syncing must re-map, not re-create: {:?}",
        again.items.iter().map(|t| &t.subject).collect::<Vec<_>>()
    );
    assert_eq!(seed::count(&store, seed::Table::Message).await, 3);
}

/// What a POP3 account does on its *second* pass.
///
/// One sync hides a whole class of defect: everything idempotent is trivially idempotent when
/// it runs once.
///
/// These do **not** exercise duplicate `remote_map` rows: those need a repeated *ingest of the
/// same message*, and a second POP3 pass does not do that: `unfetched` is empty once the bodies
/// are stored, so no header ingest runs and nothing rewrites the mapping. `mail-store`'s
/// `remote_map_identity` tests cover it directly.
mod repeated_passes {
    use super::*;

    async fn messages(store: &Store) -> u64 {
        seed::count(store, seed::Table::Message).await
    }

    /// The rows that say where a message is on the server: one per message in a POP3 maildrop.
    async fn remote_rows(store: &Store) -> u64 {
        seed::count(store, seed::Table::RemotePop3).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn syncing_three_times_stores_each_message_once() {
        let port = serve().await;
        let mut it = fixture(port).await;
        let cancel = CancellationToken::new();

        for _ in 0..3 {
            it.engine.sync(&inbox(), &cancel, now(), 50).await.unwrap();
            it.engine
                .fetch_bodies(&inbox(), &cancel, now(), 50)
                .await
                .unwrap();
        }

        assert_eq!(
            messages(&it.store).await,
            3,
            "a repeated sync duplicated mail"
        );
        assert_eq!(
            remote_rows(&it.store).await,
            3,
            "one message in one maildrop is one row"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_header_stored_once_is_not_fetched_again() {
        // The survey is everything on the server, which answers "what exists" and not "what
        // should I fetch". Using it directly re-downloaded every header in the maildrop on every
        // pass — on POP3 that is one `TOP` per message per poll, against a campus server, for
        // mail already on disk. The earlier repeat-pass test asserted nothing was *duplicated*,
        // which stayed true the whole time.
        let port = serve().await;
        let mut it = fixture(port).await;
        let cancel = CancellationToken::new();

        let first = it.engine.sync(&inbox(), &cancel, now(), 50).await.unwrap();
        assert_eq!(first.headers_fetched, 3, "the first pass fetches all three");

        let second = it.engine.sync(&inbox(), &cancel, now(), 50).await.unwrap();
        assert_eq!(
            second.headers_fetched, 0,
            "a second pass re-fetched headers already stored"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_body_fetched_once_is_not_fetched_again() {
        // `unfetched` drives the body pass. If a stored body did not clear it, every sync would
        // redownload the whole maildrop — which on POP3 also means RETR, which sets \Seen.
        let port = serve().await;
        let mut it = fixture(port).await;
        let cancel = CancellationToken::new();

        it.engine.sync(&inbox(), &cancel, now(), 50).await.unwrap();
        let first = it
            .engine
            .fetch_bodies(&inbox(), &cancel, now(), 50)
            .await
            .unwrap();
        assert!(first.bodies_fetched > 0, "{first:?}");

        let second = it
            .engine
            .fetch_bodies(&inbox(), &cancel, now(), 50)
            .await
            .unwrap();
        assert_eq!(
            second.bodies_fetched, 0,
            "bodies were downloaded a second time"
        );
    }

    /// A message deleted in webmail disappears here too, and a sweep with the maildrop intact
    /// deletes nothing.
    ///
    /// POP3's expunge diff is UIDL: the complete list of what the server still holds, and
    /// anything in remote_map missing from it was deleted elsewhere. The runtime does that diff,
    /// so this exercises the same code the IMAP sweep uses. The dangerous direction is the other
    /// one: `gone` drives deletion, so a UIDL listing this code fails to read must never look like
    /// an empty maildrop.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_sweep_removes_what_webmail_deleted_and_nothing_else() {
        for (left, expected) in [(1, 1), (3, 3)] {
            let (port, present) = serve_full().await;
            let mut it = fixture(port).await;
            let cancel = CancellationToken::new();

            it.engine.sync(&inbox(), &cancel, now(), 50).await.unwrap();
            assert_eq!(messages(&it.store).await, 3);

            // What is left in the maildrop: one of the three, or all of them.
            present.store(left, std::sync::atomic::Ordering::SeqCst);

            // The expunge interval is the longest of the three, so a sweep now would not be due.
            let later = now() + jiff::SignedDuration::from_hours(2);
            it.engine.sweep(&inbox(), &cancel, later).await.unwrap();

            assert_eq!(
                messages(&it.store).await,
                expected,
                "a sweep kept deleted mail or deleted live mail, with {left} left on the server"
            );
        }
    }
}

/// A message dated in `year`, padded to about `size` bytes.
fn dated(year: u32, subject: &str, size: usize) -> String {
    let head = format!(
        "From: someone@example.test\r\n\
         Subject: {subject}\r\n\
         Date: Mon, 1 Jan {year} 00:00:00 +0000\r\n\
         Message-ID: <{subject}@example.test>\r\n\
         \r\n"
    );
    let body = "x".repeat(size.saturating_sub(head.len() + 2));
    format!("{head}{body}\r\n")
}

/// The first sync fetches the newest mail first within each size band, headers and bodies both.
///
/// Message numbers count up as mail arrives, so the server's own order is oldest first, and a
/// 2372-message maildrop fetched that way shows the user 2004 for the first minute. The large
/// message is the newest of all and still waits for the small ones: bands come first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_sync_fetches_the_newest_mail_first_within_each_band() {
    let (port, _, heard) = serve_maildrop(vec![
        ("uidl-2020", dated(2020, "oldest", 1_000)),
        ("uidl-2021", dated(2021, "older", 1_000)),
        ("uidl-2022", dated(2022, "newer", 1_000)),
        ("uidl-2023", dated(2023, "newest-and-large", 200 * 1024)),
    ])
    .await;

    let Fixture {
        mut engine, _dir, ..
    } = fixture(port).await;
    let mailbox = inbox();
    let cancel = CancellationToken::new();

    let headers = engine.sync(&mailbox, &cancel, now(), 50).await.unwrap();
    assert_eq!(headers.headers_fetched, 4, "{:?}", headers.needs_attention);
    let bodies = engine
        .fetch_bodies(&mailbox, &cancel, now(), 50)
        .await
        .unwrap();
    assert_eq!(bodies.bodies_fetched, 4, "{:?}", bodies.needs_attention);

    let heard = heard.lock().unwrap().clone();
    let fetched = |verb: &str| -> Vec<String> {
        heard
            .iter()
            .filter_map(|line| line.strip_prefix(verb))
            .map(|rest| rest.split_whitespace().next().unwrap_or("").to_owned())
            .collect()
    };
    assert_eq!(fetched("TOP "), ["3", "2", "1", "4"], "{heard:?}");
    assert_eq!(fetched("RETR "), ["3", "2", "1", "4"], "{heard:?}");
}

/// A conversation the window asks for is fetched ahead of the backlog, whatever its age, and a
/// message the window is fetching for itself is left to it (`mail_core::runtime::wanted`).
/// `wanted` is process-global, and this is its only user in the `runtime` binary (all of
/// `tests/runtime/`): no second test there may touch it.
/// Four messages a maildrop holds, one conversation each, oldest first.
fn dated_four() -> Vec<(&'static str, String)> {
    vec![
        ("uidl-2020", dated(2020, "oldest", 1_000)),
        ("uidl-2021", dated(2021, "older", 1_000)),
        ("uidl-2022", dated(2022, "newer", 1_000)),
        ("uidl-2023", dated(2023, "newest-and-large", 200 * 1024)),
    ]
}

/// Sync a maildrop of [`dated_four`] with an engine holding `wanted`, and fetch its bodies, with
/// `ask` the subject of the conversation shown and `claimed` that of the message the window is
/// fetching for itself. The order the maildrop was asked for them in.
async fn bodies_fetched_with(
    wanted: Wanted,
    ask: Option<&str>,
    claimed: Option<&str>,
) -> Vec<String> {
    let (port, _, heard) = serve_maildrop(dated_four()).await;
    let Fixture {
        store,
        engine,
        _dir,
    } = fixture(port).await;
    let mut engine = engine.with_wanted(wanted.clone());
    let mailbox = inbox();
    let cancel = CancellationToken::new();

    let headers = engine.sync(&mailbox, &cancel, now(), 50).await.unwrap();
    assert_eq!(headers.headers_fetched, 4, "{:?}", headers.needs_attention);

    let listed = threads(
        &store,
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
    )
    .await
    .items;
    let thread = |subject: &str| {
        listed
            .iter()
            .find(|t| t.subject == subject)
            .unwrap_or_else(|| panic!("no {subject:?}"))
            .id
    };
    if let Some(subject) = ask {
        wanted.ask_first(&[thread(subject)]);
    }
    let claim = match claimed {
        Some(subject) => {
            let id = thread(subject);
            let held = in_read!(store, |read| read::thread(&mut read, id)
                .await
                .unwrap()
                .unwrap());
            Some(wanted.claim(held.messages[0]))
        }
        None => None,
    };
    let bodies = engine
        .fetch_bodies(&mailbox, &cancel, now(), 50)
        .await
        .unwrap();
    drop(claim);
    let fetched = if claimed.is_some() { 3 } else { 4 };
    assert_eq!(
        bodies.bodies_fetched, fetched,
        "{:?}",
        bodies.needs_attention
    );

    let heard = heard.lock().unwrap().clone();
    heard
        .iter()
        .filter_map(|line| line.strip_prefix("RETR "))
        .map(str::to_owned)
        .collect()
}

/// A conversation the window asks for is fetched ahead of the backlog, whatever its age, and a
/// message the window is fetching for itself is left to it (`mail_core::runtime::wanted`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_body_pass_fetches_what_the_window_is_showing_first() {
    // The oldest conversation is on the screen; the window is fetching `older` itself. Asked for
    // first, the claimed one not at all, then the backlog by band as before.
    let retr = bodies_fetched_with(Wanted::default(), Some("oldest"), Some("older")).await;
    assert_eq!(retr, ["1", "3", "4"]);
}

/// What one window shows is its engines' alone: two engines holding different `Wanted`s fetch
/// the same maildrop in their own orders, run side by side, and one holding none in the ordinary
/// one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn engines_with_different_wanted_sets_fetch_in_their_own_orders() {
    let (oldest, newer, none) = (Wanted::default(), Wanted::default(), Wanted::default());
    let (first, second, third) = tokio::join!(
        bodies_fetched_with(oldest, Some("oldest"), None),
        bodies_fetched_with(newer, Some("older"), None),
        bodies_fetched_with(none, None, None),
    );
    // Asked for first, then the backlog by size band, newest first within one.
    assert_eq!(first, ["1", "3", "2", "4"]);
    assert_eq!(second, ["2", "3", "1", "4"]);
    assert_eq!(third, ["3", "2", "1", "4"]);
}
