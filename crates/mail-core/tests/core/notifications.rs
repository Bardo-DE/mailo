//! New-mail notifications from the store and from a real watch loop.
//!
//! Nothing here raises a desktop notification: every test hands the loop a recorder. The pure
//! halves — which arrival is announced, how a burst is batched — are tables in `notify.rs`; this
//! file is what needs a store or a socket: the floor surviving a restart, a first backfill staying
//! quiet, and a watch's passes fetching new mail from an IMAP server and announcing it.

use crate::support::{account, now};
use jiff::Timestamp;
use mail_core::Store;
use mail_core::engine::AccountEngine;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::notify;
use mail_core::sync;
use mail_domain::*;
use mail_logic::notify::{Notification, Notifier, Opens};
use mail_proto::backend::{Authenticate, ImapBackend};
use mail_proto::{ImapAuth, ImapCommand, ImapSession};
use mail_store::account::{self, NewAccount};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const ME: &str = "me@example.test";

/// Every notification the loop raised, in order.
#[derive(Debug, Default)]
struct Recorder(Mutex<Vec<Notification>>);

impl Notifier for Recorder {
    fn show(&self, notification: &Notification) {
        self.0.lock().unwrap().push(notification.clone());
    }
}

impl Recorder {
    fn seen(&self) -> Vec<Notification> {
        self.0.lock().unwrap().clone()
    }
}

/// The store in `dir`, opened afresh: a second call is a new process on the same database.
async fn open(dir: &std::path::Path) -> Store {
    Store::open(&dir.join("mail.db")).await.unwrap()
}

/// `store` with the account, planned as `plan`.
async fn with_account(store: &Store, plan: &AccountPlan) {
    in_write!(store, |write| account::put(
        &mut write,
        &NewAccount {
            id: &account(),
            plan,
            caps: None,
            at: now(),
        },
    )
    .await
    .unwrap());
}

fn plan(port: u16) -> AccountPlan {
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

/// A watch asks whose mail it says as each pass ends, so a change of the setting is followed
/// from the next pass and not only from the next start.
#[tokio::test]
async fn a_watch_asks_whose_mail_is_said_at_the_end_of_every_pass() {
    use sync::report::{AccountReport, Counts, PassEnd};
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path()).await;
    with_account(&store, &plan(1)).await;
    let recorder = Recorder::default();
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let whom = || {
        asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        mail_logic::notify::Whom::Everyone
    };
    let announce = sync::Announce::To {
        store: &store,
        notifier: &recorder,
        whom: &whom,
    };
    let end = PassEnd::Finished(AccountReport {
        account: account(),
        address: ME.to_owned(),
        counts: Counts::default(),
        trouble: Vec::new(),
    });
    let at = jiff::civil::date(2026, 9, 24)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    for pass in 1..=3 {
        sync::watcher::told(&end, announce, at, &|_| {}).await;
        assert_eq!(
            asked.load(std::sync::atomic::Ordering::SeqCst),
            pass,
            "asked once for each pass"
        );
    }
}

#[tokio::test]
async fn the_floor_is_armed_once_and_a_restart_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let first = jiff::civil::date(2026, 9, 24)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let later = jiff::civil::date(2026, 9, 25)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    {
        let store = open(dir.path()).await;
        with_account(&store, &plan(1)).await;
        assert_eq!(
            notify::floor::armed(&store, &account(), first)
                .await
                .unwrap(),
            first
        );
        assert_eq!(
            notify::floor::armed(&store, &account(), later)
                .await
                .unwrap(),
            first,
            "a later pass does not move it"
        );
    }
    // A new process on the same database: re-arming here would silence everything that arrived
    // while nothing was watching.
    let store = open(dir.path()).await;
    assert_eq!(
        notify::floor::armed(&store, &account(), later)
            .await
            .unwrap(),
        first
    );
}

/// A message as a header pass would have stored it.
async fn stored(store: &Store, n: u128, from: &str, date: Timestamp) -> MessageId {
    stored_as(store, n, from, date, &format!("message {n}"), Body::Absent).await
}

/// A message with this `subject` and `body`, as a pass would have stored it.
async fn stored_as(
    store: &Store,
    n: u128,
    from: &str,
    date: Timestamp,
    subject: &str,
    body: Body,
) -> MessageId {
    let id = MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n));
    let message = Message {
        id,
        thread: ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n)),
        account: account(),
        key: MessageKey::Rfc(
            mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
        ),
        date,
        from: Some(Address {
            name: None,
            email: from.parse().unwrap(),
        }),
        reply_to: Vec::new(),
        to: Vec::new(),
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: subject.to_owned(),
        in_reply_to: None,
        references: Vec::new(),
        rfc_message_id: None,
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: Vec::new(),
        body,
        attachments: Vec::new(),
    };
    in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::MessageUpsert(Box::new(message))],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
    id
}

#[tokio::test]
async fn an_accounts_first_backfill_raises_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path()).await;
    with_account(&store, &plan(1)).await;
    let watched = jiff::civil::date(2026, 9, 24)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    // Two hundred messages from the years before, all unread, all stored by this pass.
    let mut arrived = Vec::new();
    for n in 0..200 {
        arrived.push(
            stored(
                &store,
                n,
                "ada@example.test",
                watched - jiff::SignedDuration::from_hours(24 * (n as i64 + 1)),
            )
            .await,
        );
    }
    let recorder = Recorder::default();
    let raised = notify::announce(
        &store,
        account(),
        &arrived,
        &[],
        &recorder,
        mail_logic::notify::Whom::Everyone,
        watched,
    )
    .await
    .unwrap();
    assert_eq!(raised, 0);
    assert!(recorder.seen().is_empty(), "{:?}", recorder.seen());

    // The next pass stores one that is actually new, and one this user sent from elsewhere.
    let later = watched + jiff::SignedDuration::from_mins(5);
    let new = stored(&store, 500, "bob@example.test", later).await;
    let mine = stored(&store, 501, "ME@example.test", later).await;
    notify::announce(
        &store,
        account(),
        &[new, mine],
        &[],
        &recorder,
        mail_logic::notify::Whom::Everyone,
        later,
    )
    .await
    .unwrap();
    let seen = recorder.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].summary, "bob@example.test");
    assert_eq!(seen[0].body, "message 500");
    assert_eq!(
        seen[0].opens,
        Opens::Thread(ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + 500)))
    );
}

/// A new message with a one-time code is announced as every other is, by its sender and its
/// subject, as Apple Mail, Gmail and Outlook do: the code is never the headline, never offered
/// to copy and never copied on arrival, whether it is in the subject, in a body not here or in
/// the HTML of a message that has no plain part.
#[tokio::test]
async fn an_announcement_is_the_ordinary_banner_whatever_code_the_message_carries() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path()).await;
    with_account(&store, &plan(1)).await;
    let watched = jiff::civil::date(2026, 9, 24)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    notify::floor::armed(&store, &account(), watched)
        .await
        .unwrap();
    let later = watched + jiff::SignedDuration::from_mins(5);
    let headers = stored_as(
        &store,
        600,
        "no-reply@service.example",
        later,
        "482913 is your Example code",
        Body::Absent,
    )
    .await;
    let html = b"From: no-reply@bank.example\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
        <html><body><p>Your verification code is <b>771204</b>.</p></body></html>\r\n";
    let raw = in_write!(store, |write| mail_store::blob::put(&mut write, html)
        .await
        .unwrap());
    let html_only = stored_as(
        &store,
        601,
        "no-reply@bank.example",
        later,
        "Sign in to your bank",
        Body::Present { text: None, raw },
    )
    .await;
    let plain = stored(&store, 602, "ada@example.test", later).await;

    let recorder = Recorder::default();
    let raised = notify::announce(
        &store,
        account(),
        &[headers, html_only, plain],
        &[],
        &recorder,
        mail_logic::notify::Whom::Everyone,
        later,
    )
    .await
    .unwrap();
    assert_eq!(raised, 3);
    let seen = recorder.seen();
    assert_eq!(seen[0].summary, "no-reply@service.example");
    assert_eq!(seen[0].body, "482913 is your Example code");
    assert_eq!(seen[1].summary, "no-reply@bank.example");
    assert_eq!(seen[1].body, "Sign in to your bank");
    assert_eq!(seen[2].summary, "ada@example.test");
    assert!(
        seen.iter().all(|n| !n.summary.contains("771204")),
        "a code read from a body is not on the notification"
    );
}

/// "Notify for: VIPs only": of one pass's new mail only the VIP's is said, the VIPs read from
/// the store as the pass ends, so one marked between passes is heard on the next.
#[tokio::test]
async fn vips_only_says_a_vip_s_new_mail_and_holds_back_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path()).await;
    with_account(&store, &plan(1)).await;
    let watched = jiff::civil::date(2026, 9, 24)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    notify::floor::armed(&store, &account(), watched)
        .await
        .unwrap();
    let recorder = Recorder::default();
    in_write!(store, |write| mail_store::contact::put_vip(
        &mut write,
        "Dana@Example.test",
        Some("Dana")
    )
    .await
    .unwrap());

    let later = watched + jiff::SignedDuration::from_mins(5);
    let dana = stored(&store, 600, "dana@example.test", later).await;
    let bob = stored(&store, 601, "bob@example.test", later).await;
    let raised = notify::announce(
        &store,
        account(),
        &[dana, bob],
        &[],
        &recorder,
        mail_logic::notify::Whom::Vips,
        later,
    )
    .await
    .unwrap();
    let seen = recorder.seen();
    assert_eq!(raised, 1, "{seen:?}");
    assert_eq!(seen[0].summary, "dana@example.test");

    // Bob marked now: his next message is heard, and everyone's again under All new mail.
    in_write!(store, |write| mail_store::contact::put_vip(
        &mut write,
        "bob@example.test",
        None
    )
    .await
    .unwrap());
    let again = later + jiff::SignedDuration::from_mins(5);
    let from_bob = stored(&store, 602, "bob@example.test", again).await;
    let from_cy = stored(&store, 603, "cy@example.test", again).await;
    notify::announce(
        &store,
        account(),
        &[from_bob, from_cy],
        &[],
        &recorder,
        mail_logic::notify::Whom::Vips,
        again,
    )
    .await
    .unwrap();
    let from_eve = stored(&store, 604, "eve@example.test", again).await;
    notify::announce(
        &store,
        account(),
        &[from_eve],
        &[],
        &recorder,
        mail_logic::notify::Whom::Everyone,
        again,
    )
    .await
    .unwrap();
    let said: Vec<String> = recorder.seen().into_iter().map(|n| n.summary).collect();
    assert_eq!(
        said,
        ["dana@example.test", "bob@example.test", "eve@example.test"]
    );
}

/// Under "VIPs only" a rule whose action is Notify is the person's explicit ask, so it is
/// heard for a sender who is not a VIP; it does not lift the floor or the user's own mail.
#[tokio::test]
async fn a_rule_that_notifies_is_heard_under_vips_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path()).await;
    with_account(&store, &plan(1)).await;
    let watched = jiff::civil::date(2026, 9, 24)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    notify::floor::armed(&store, &account(), watched)
        .await
        .unwrap();
    let recorder = Recorder::default();
    let later = watched + jiff::SignedDuration::from_mins(5);
    let asked = stored(&store, 700, "bob@example.test", later).await;
    let not_asked = stored(&store, 701, "cy@example.test", later).await;
    let before_floor = stored(
        &store,
        702,
        "eve@example.test",
        watched - jiff::SignedDuration::from_hours(24),
    )
    .await;
    let mine = stored(&store, 703, "ME@example.test", later).await;
    let raised = notify::announce(
        &store,
        account(),
        &[asked, not_asked, before_floor, mine],
        &[asked, before_floor, mine],
        &recorder,
        mail_logic::notify::Whom::Vips,
        later,
    )
    .await
    .unwrap();
    let seen = recorder.seen();
    assert_eq!(raised, 1, "{seen:?}");
    assert_eq!(seen[0].summary, "bob@example.test");
}

/// What the fake server holds: UID, raw bytes and flags, which a test adds to while the client
/// is watching.
type Maildrop = Arc<Mutex<Vec<(u32, String, Vec<String>)>>>;

fn raw(uid: u32, from: &str, subject: &str, date: Timestamp) -> String {
    format!(
        "From: {from}\r\n\
         To: {ME}\r\n\
         Subject: {subject}\r\n\
         Date: {}\r\n\
         Message-ID: <{uid}@example.test>\r\n\
         \r\n\
         body of {uid}\r\n",
        jiff::fmt::rfc2822::to_string(&date.to_zoned(jiff::tz::TimeZone::UTC)).unwrap()
    )
}

/// An IMAP server on a real socket, after the one in `mail-core/tests/runtime/imap_end_to_end.rs`:
/// only as much of RFC 3501 as the client uses, with a maildrop that can grow, and an IDLE that
/// reports the moment it does.
///
/// Also returns how many times a client has begun to `IDLE`, so a test can add mail at a
/// known point in the loop. Mail added between a pass's survey and the `EXAMINE` before its
/// `IDLE` is counted in that `EXAMINE`, not announced by the `IDLE`; the client catches it by
/// comparing `UIDNEXT`, and `a_watch_…` waits for `IDLE` only to keep its ordering exact.
async fn serve(drop: Maildrop) -> (u16, Idling) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let idling = Idling::default();
    let counting = idling.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(session(sock, drop.clone(), counting.clone()));
        }
    });
    (port, idling)
}

/// How many `IDLE`s the fake server has begun.
type Idling = Arc<std::sync::atomic::AtomicUsize>;

async fn session(mut sock: tokio::net::TcpStream, drop: Maildrop, idling: Idling) {
    if sock
        .write_all(b"* OK [CAPABILITY IMAP4rev1 IDLE] server ready\r\n")
        .await
        .is_err()
    {
        return;
    }
    let mut buf = Vec::new();
    let mut idle_tag: Option<String> = None;
    // How many messages this connection's SELECT reported. A real server's IDLE reports any
    // change since then, not only one that happens after IDLE begins.
    let mut selected = 0;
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
            let upper = parts.next().unwrap_or("").to_uppercase();
            let held = drop.lock().unwrap().clone();

            let reply = if upper.starts_with("CAPABILITY") {
                format!("* CAPABILITY IMAP4rev1 IDLE\r\n{tag} OK done\r\n")
            } else if upper.starts_with("LOGIN") || upper.starts_with("NOOP") {
                format!("{tag} OK done\r\n")
            } else if upper.starts_with("LIST") {
                format!("* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n{tag} OK done\r\n")
            } else if upper.starts_with("LSUB") {
                // A folder listing is `LIST` then `LSUB`; a pass lists folders once per account.
                format!("* LSUB () \"/\" \"INBOX\"\r\n{tag} OK done\r\n")
            } else if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
                let next = held.iter().map(|(uid, ..)| uid + 1).max().unwrap_or(1);
                selected = held.len();
                format!(
                    "* {} EXISTS\r\n\
                     * OK [UIDVALIDITY 42] uids valid\r\n\
                     * OK [UIDNEXT {next}] next\r\n\
                     {tag} OK [READ-ONLY] done\r\n",
                    held.len()
                )
            } else if upper.starts_with("UID FETCH") {
                fetch(&held, &upper, &tag)
            } else if upper.starts_with("UID SEARCH") {
                let uids: Vec<String> = held.iter().map(|(uid, ..)| uid.to_string()).collect();
                format!("* SEARCH {}\r\n{tag} OK done\r\n", uids.join(" "))
            } else if upper.starts_with("IDLE") {
                // Parked, as a real server parks, until the maildrop differs from what SELECT
                // reported; then the new count, which is the only thing IDLE is for.
                idle_tag = Some(tag.clone());
                if sock.write_all(b"+ idling\r\n").await.is_err() {
                    return;
                }
                idling.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let grown = loop {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    let now = drop.lock().unwrap().len();
                    if now != selected {
                        break now;
                    }
                };
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the fake server's client may have hung up first"
                )]
                let _ = sock
                    .write_all(format!("* {grown} EXISTS\r\n").as_bytes())
                    .await;
                continue;
            } else if tag.eq_ignore_ascii_case("DONE") {
                match idle_tag.take() {
                    Some(idle) => format!("{idle} OK idle done\r\n"),
                    None => "* BAD DONE without IDLE\r\n".to_owned(),
                }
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
                format!("{tag} BAD unknown command\r\n")
            };
            if sock.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

/// `UID FETCH`: whole messages, headers, or the survey, answered in mailbox order.
fn fetch(held: &[(u32, String, Vec<String>)], upper: &str, tag: &str) -> String {
    let set = upper
        .strip_prefix("UID FETCH ")
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or("");
    let named: Vec<u32> = set.split(',').filter_map(|n| n.parse().ok()).collect();
    let mut out = String::new();
    for (seq, (uid, raw, flags)) in held.iter().enumerate() {
        if !set.contains(':') && !named.contains(uid) {
            continue;
        }
        let flags = flags.join(" ");
        let item = if upper.contains("BODY.PEEK[HEADER]") {
            let head = raw.split("\r\n\r\n").next().unwrap_or("").to_owned() + "\r\n\r\n";
            format!("FLAGS ({flags}) BODY[HEADER] {{{}}}\r\n{head}", head.len())
        } else if upper.contains("BODY.PEEK[]") {
            format!("BODY[] {{{}}}\r\n{raw}", raw.len())
        } else {
            format!("FLAGS ({flags}) RFC822.SIZE {}", raw.len())
        };
        out.push_str(&format!("* {} FETCH (UID {uid} {item})\r\n", seq + 1));
    }
    out.push_str(&format!("{tag} OK done\r\n"));
    out
}

fn engine(port: u16, store: Arc<Store>) -> AccountEngine<ImapBackend> {
    let auth = ImapAuth {
        username: ME.to_owned(),
        credential: mail_proto::Credential::password("s3cr3t".to_owned()),
        sasl: vec![SaslMech::Plain],
    };
    let backend = ImapBackend::new(
        account(),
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
    AccountEngine::new(
        account(),
        plan(port),
        backend,
        store,
        mail_core::secrets::Vault::in_memory(),
    )
}

/// Run a watch's passes for one account until `until` says stop, or give up after a while.
///
/// The scheduler (`mail_core::engine::schedule`) decides when a watch passes; what is checked here is
/// what the watch does with each pass that ends, so the passes are run on a short timer and each
/// is handed to [`sync::watcher::told`], as the watch does. It never returns of its own accord,
/// so it is raced against `until`, which the test uses to add mail to the server and decide when
/// it has seen enough.
async fn watching<F: std::future::Future<Output = ()>>(
    port: u16,
    store: &Arc<Store>,
    recorder: &Recorder,
    until: F,
) {
    let mut engine = engine(port, store.clone());
    let account = mail_logic::accounts::Configured {
        id: account(),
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
        account: account.id.clone(),
        path: "INBOX".to_owned(),
    }];
    let cancel = CancellationToken::new();
    let announce = sync::Announce::To {
        store: store.as_ref(),
        notifier: recorder,
        whom: &|| mail_logic::notify::Whom::Everyone,
    };
    let loop_ = async {
        loop {
            let at = Timestamp::now();
            let end = sync::drive(&mut engine, &account, &inbox, &cancel, at).await;
            sync::watcher::told(&end, announce, at, &|_| {}).await;
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    };
    let raced = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::select! {
            _ = loop_ => panic!("the watch loop returned on its own"),
            _ = until => {}
        }
    })
    .await;
    assert!(raced.is_ok(), "the watch never got there");
}

/// Poll `ready` until it holds, yielding to the loop in between.
async fn eventually(ready: impl AsyncFn() -> bool) {
    while !ready().await {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_watch_announces_what_arrives_and_not_what_was_already_there() {
    let old = jiff::civil::date(2023, 11, 14)
        .at(22, 13, 20, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let drop: Maildrop = Arc::new(Mutex::new(vec![
        // Unread, and years old: the first backfill must not announce either.
        (
            101,
            raw(101, "Ada <ada@example.test>", "old news", old),
            vec![],
        ),
        (
            102,
            raw(102, "Bob <bob@example.test>", "older news", old),
            vec![],
        ),
    ]));
    let (port, _idling) = serve(drop.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(open(dir.path()).await);
    with_account(&store, &plan(port)).await;
    let recorder = Recorder::default();

    // Every message the account holds, whatever its mailbox.
    let count = async || seed::message_ids(&store, &account()).await.len();
    watching(port, &store, &recorder, async {
        // The backfill lands, quietly.
        eventually(async || count().await == 2).await;
        // Then mail arrives while the loop is watching: one worth announcing, one already read
        // elsewhere, and one this user sent from another device.
        let now = Timestamp::now() + jiff::SignedDuration::from_mins(1);
        drop.lock().unwrap().extend([
            (
                103,
                raw(103, "Cy <cy@example.test>", "lunch on friday", now),
                vec![],
            ),
            (
                104,
                raw(104, "Dee <dee@example.test>", "read on the phone", now),
                vec!["\\Seen".to_owned()],
            ),
            (105, raw(105, ME, "note to self", now), vec![]),
        ]);
        eventually(async || count().await == 5 && !recorder.seen().is_empty()).await;
    })
    .await;

    let seen = recorder.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].summary, "Cy");
    assert_eq!(seen[0].body, "lunch on friday");
    assert_eq!(seen[0].account, account());
    let Opens::Thread(thread) = seen[0].opens else {
        panic!("one message opens its conversation: {:?}", seen[0].opens);
    };
    assert_eq!(
        in_read!(store, |read| mail_core::read::thread(&mut read, thread)
            .await
            .unwrap()
            .unwrap())
        .summary
        .subject,
        "lunch on friday",
        "the thread a click would open is the one announced"
    );

    // A restart: a new loop over the same database. What was there before is not said again —
    // not the backfill, and not the message already announced — and what arrives next is.
    let store = Arc::new(open(dir.path()).await);
    let again = Recorder::default();
    watching(port, &store, &again, async {
        // A pass over what is already held, with nothing new.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(again.seen().is_empty(), "{:?}", again.seen());
        let now = Timestamp::now() + jiff::SignedDuration::from_mins(1);
        drop.lock().unwrap().push((
            106,
            raw(106, "Eve <eve@example.test>", "after the restart", now),
            vec![],
        ));
        eventually(async || !again.seen().is_empty()).await;
    })
    .await;
    let seen = again.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].body, "after the restart");
}

fn caps() -> AccountCaps {
    AccountCaps {
        watch: WatchMode::Idle,
        // Fresh, so the loop does not stop to re-read capabilities.
        observed_at: Timestamp::now(),
        ..crate::support::caps()
    }
}
