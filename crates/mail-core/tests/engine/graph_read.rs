//! Reading a mailbox through Microsoft Graph: an engine driven against a
//! listener in this process that plays Graph's side — folders and their children, delta pages
//! and links, `$value` bodies, `PATCH`es and moves, throttling, and a token it stops accepting.
//!
//! Nothing here reaches the network. What matters is visible from both sides: what the listener
//! was asked, with which token, and what the store holds afterwards.

use crate::fixture::{acct_account, inbox, now};
use jiff::SignedDuration;
use mail_auth::Credential;
use mail_auth::OAuthClient;
use mail_auth::SecretText;
use mail_auth::{Held, OAuthTokens, TokenSource};
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::{GraphEngine, RuntimeError, Searched, SyncReport};
use mail_core::{Store, read};
use mail_domain::OAuthIssuer;
use mail_domain::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------------------------
// A listener that answers as a script says.

#[derive(Debug, Default, Clone)]
struct Request {
    method: String,
    /// Path and query, as sent.
    target: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

type Seen = Arc<Mutex<Vec<Request>>>;

struct Answer {
    status: &'static str,
    headers: String,
    body: String,
}

fn ok(body: Value) -> Answer {
    Answer {
        status: "200 OK",
        headers: String::new(),
        body: body.to_string(),
    }
}

fn status(status: &'static str, body: &str) -> Answer {
    Answer {
        status,
        headers: String::new(),
        body: body.to_owned(),
    }
}

/// What the listener says to a request, given its own port for the links it hands out.
type Script = Arc<dyn Fn(&Request, u16) -> Answer + Send + Sync>;

async fn serve(script: Script) -> (u16, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let recording = seen.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let (seen, script) = (recording.clone(), script.clone());
            tokio::spawn(async move {
                let mut reader = BufReader::new(sock);
                // One connection may carry several requests.
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let mut parts = line.split_whitespace();
                    let mut request = Request {
                        method: parts.next().unwrap_or_default().to_owned(),
                        target: parts.next().unwrap_or_default().to_owned(),
                        ..Request::default()
                    };
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).await.unwrap();
                        let line = line.trim_end();
                        if line.is_empty() {
                            break;
                        }
                        if let Some((name, value)) = line.split_once(':') {
                            request
                                .headers
                                .push((name.trim().to_owned(), value.trim().to_owned()));
                        }
                    }
                    let length: usize = request
                        .header("content-length")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).await.unwrap();
                    request.body = String::from_utf8_lossy(&body).into_owned();
                    let answer = graph(&request).unwrap_or_else(|| script(&request, port));
                    seen.lock().unwrap().push(request);
                    let reply = format!(
                        "HTTP/1.1 {}\r\ncontent-type: application/json\r\n{}\
                         content-length: {}\r\n\r\n{}",
                        answer.status,
                        answer.headers,
                        answer.body.len(),
                        answer.body
                    );
                    if reader.get_mut().write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, seen)
}

fn me(port: u16) -> String {
    format!("http://127.0.0.1:{port}/v1.0/me")
}

// ---------------------------------------------------------------------------------------------
// Graph's side: a mailbox of folders and messages.

/// What every Graph answers whatever the mailbox: a delta that asks to expand extended
/// properties is refused, as Graph refuses it, and a `$batch` gets each message's properties.
fn graph(request: &Request) -> Option<Answer> {
    if request.path().ends_with("/messages/delta") && request.target.contains("expand") {
        return Some(status(
            "400 Bad Request",
            r#"{"error":{"code":"BadRequest","message":"Parsing OData Select and Expand failed: Value cannot be null. (Parameter 'initialState')"}}"#,
        ));
    }
    if request.method != "POST" || request.path() != "/v1.0/$batch" {
        return None;
    }
    let body = request.json();
    let responses: Vec<Value> = body["requests"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|asked| {
            let url = asked["url"].as_str().unwrap_or_default();
            let id = url
                .strip_prefix("/me/messages/")
                .and_then(|rest| rest.split('?').next())
                .unwrap_or_default();
            let known = PROPERTIES.iter().find(|(known, ..)| *known == id);
            match (known, url.contains("expand")) {
                (Some((_, size, parent)), true) => {
                    let mut found =
                        vec![json!({ "id": "Integer 0xe08", "value": size.to_string() })];
                    if let Some(parent) = parent {
                        found.push(json!({ "id": "String 0x1042", "value": parent }));
                        found.push(json!({ "id": "String 0x1039", "value": parent }));
                    }
                    json!({ "id": asked["id"], "status": 200,
                            "body": { "id": id, "singleValueExtendedProperties": found } })
                }
                _ => json!({ "id": asked["id"], "status": 404,
                             "body": { "error": { "code": "ErrorItemNotFound" } } }),
            }
        })
        .collect();
    Some(ok(json!({ "responses": responses })))
}

/// Each message's size, and the message it answers, as its extended properties say.
const PROPERTIES: [(&str, u64, Option<&str>); 6] = [
    ("G1", 2_000, None),
    ("G2", 900_000, None),
    ("G3", 1_000, None),
    ("G4", 500, Some("<m1@example.test>")),
    ("S7", 4_000, None),
    ("S8", 4_000, None),
];

/// A delta entry for message `n`, in the shape Graph returns with the properties selected.
fn entry(id: &str, n: u32, read: bool) -> Value {
    json!({
        "id": id,
        "internetMessageId": format!("<m{n}@example.test>"),
        "receivedDateTime": format!("2026-09-2{}T08:00:00Z", n % 10),
        "sentDateTime": format!("2026-09-2{}T07:59:00Z", n % 10),
        "isRead": read,
        "flag": { "flagStatus": "notFlagged" },
        "subject": format!("message {n}"),
        "from": { "emailAddress": { "name": "Ada", "address": "ada@example.test" } },
        "toRecipients": [ { "emailAddress": { "name": "Me", "address": "me@example.test" } } ],
        "ccRecipients": [],
        "hasAttachments": false,
    })
}

fn removed(id: &str) -> Value {
    json!({ "id": id, "@removed": { "reason": "deleted" } })
}

fn mime(n: u32) -> String {
    format!(
        "From: Ada <ada@example.test>\r\nTo: Me <me@example.test>\r\nSubject: message {n}\r\n\
         Message-ID: <m{n}@example.test>\r\nDate: Mon, 21 Sep 2026 07:59:00 +0000\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nthe body of message {n}\r\n"
    )
}

/// The well-known folders and a listing with children, answered for any request about folders.
fn folders(request: &Request, port: u16) -> Option<Answer> {
    let path = request.path();
    let known = |name: &str, id: &str| {
        (path == format!("/v1.0/me/mailFolders/{name}")).then(|| ok(json!({ "id": id })))
    };
    if let Some(answer) = known("inbox", "ID-INBOX")
        .or_else(|| known("sentitems", "ID-SENT"))
        .or_else(|| known("archive", "ID-ARCHIVE"))
    {
        return Some(answer);
    }
    if path.starts_with("/v1.0/me/mailFolders/")
        && ["drafts", "deleteditems", "junkemail"]
            .iter()
            .any(|n| path.ends_with(n))
    {
        return Some(status(
            "404 Not Found",
            r#"{"error":{"code":"ErrorItemNotFound"}}"#,
        ));
    }
    let folder = |id: &str, name: &str, children: u32| json!({ "id": id, "displayName": name, "childFolderCount": children, "isHidden": false });
    match path {
        "/v1.0/me/mailFolders" if !request.target.contains("skiptoken") => Some(ok(json!({
            "value": [
                folder("ID-INBOX", "Inbox", 1),
                folder("ID-SENT", "Sent Items", 0),
                folder("ID-ARCHIVE", "Archive", 0),
            ],
            "@odata.nextLink": format!("{}/mailFolders?$top=100&$skiptoken=2", me(port)),
        }))),
        "/v1.0/me/mailFolders" => Some(ok(json!({
            "value": [
                folder("ID-PROJECTS", "Projects", 1),
                { "id": "ID-HIDDEN", "displayName": "Hidden", "childFolderCount": 0, "isHidden": true },
            ],
        }))),
        "/v1.0/me/mailFolders/ID-INBOX/childFolders" => Some(ok(json!({
            "value": [ folder("ID-RECEIPTS", "Receipts", 0) ],
        }))),
        "/v1.0/me/mailFolders/ID-PROJECTS/childFolders" => Some(ok(json!({
            "value": [ folder("ID-2026", "2026", 0) ],
        }))),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// This side: an engine for an account that reads through Graph.

fn caps() -> AccountCaps {
    presets::receive_through_graph(presets::microsoft_preset("me@example.test", now()))
        .expected_caps
}

fn plan() -> AccountPlan {
    presets::receive_through_graph(presets::microsoft_preset("me@example.test", now())).plan
}

fn token(access: &str) -> Credential {
    Credential::OAuth {
        access: SecretText::new(access.to_owned()),
        refresh: SecretText::new("r1".to_owned()),
        expires_at: now() + SignedDuration::from_hours(1),
        granted: None,
    }
}

fn key(purpose: mail_auth::Slot) -> mail_auth::Entry {
    mail_auth::Entry::new(&acct_account(), purpose)
}

struct Account {
    engine: GraphEngine,
    store: Arc<Store>,
    secrets: mail_auth::Vault,
    _dir: tempfile::TempDir,
}

async fn account(port: u16) -> Account {
    account_with(port, caps()).await
}

/// An engine as a pass makes one: it knows nothing yet but `caps`.
fn engine(port: u16, caps: AccountCaps, store: &Arc<Store>) -> GraphEngine {
    engine_with(port, caps, store, Arc::new(Held::new(token("graph-token"))))
}

fn engine_with(
    port: u16,
    caps: AccountCaps,
    store: &Arc<Store>,
    tokens: Arc<dyn TokenSource>,
) -> GraphEngine {
    GraphEngine::new(acct_account(), &plan(), caps, store.clone(), tokens)
        .unwrap()
        .at(me(port))
}

/// What a sync of `mailbox` came to.
async fn sync(engine: &mut GraphEngine, mailbox: &MailboxRef) -> Result<SyncReport, RuntimeError> {
    let mut report = SyncReport::default();
    engine
        .sync(mailbox, &CancellationToken::new(), now(), 200, &mut report)
        .await?;
    Ok(report)
}

/// List the folders, and give them as the store then holds them.
async fn listed(it: &mut Account) -> Vec<Folder> {
    it.engine
        .refresh_folders(&CancellationToken::new(), now())
        .await
        .unwrap();
    in_read!(it.store, |reader| mail_store::folder::list(
        &mut reader,
        &acct_account()
    )
    .await
    .unwrap())
    .into_iter()
    .map(|stored| stored.folder)
    .collect()
}

async fn account_with(port: u16, caps: AccountCaps) -> Account {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
    let secrets: mail_auth::Vault = mail_auth::Vault::in_memory();
    for purpose in [
        mail_auth::Slot::IncomingPassword,
        mail_auth::Slot::IncomingPassword,
    ] {
        secrets
            .blocking_set(&key(purpose), &token("sign-in"))
            .unwrap();
    }
    secrets
        .blocking_set(
            &key(mail_auth::Slot::OutgoingPassword),
            &token("graph-token"),
        )
        .unwrap();
    let engine = engine(port, caps, &store);
    Account {
        engine,
        store,
        secrets,
        _dir: dir,
    }
}

/// The message whose `Message-ID` is `<m{n}@example.test>`.
async fn held(store: &Store, n: u32) -> Option<Message> {
    let id = in_read!(store, |reader| mail_store::message::by_rfc_id(
        &mut reader,
        &acct_account(),
        &mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
    )
    .await
    .unwrap())?;
    in_read!(store, |reader| read::message(&mut reader, id)
        .await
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

/// The place kept for `mailbox`, if one is.
async fn cursor(store: &Store, mailbox: &MailboxRef) -> Option<SyncCursor> {
    in_read!(store, |reader| mail_store::sync::cursor(
        &mut reader,
        mailbox
    )
    .await
    .unwrap())
}

/// What the store says of the account's server.
async fn stored_caps(store: &Store) -> Option<AccountCaps> {
    in_read!(store, |reader| mail_store::account::caps(
        &mut reader,
        &acct_account()
    )
    .await
    .unwrap())
}

fn delta_requests(seen: &Seen) -> Vec<Request> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|r| r.path().ends_with("/messages/delta"))
        .cloned()
        .collect()
}

/// An inbox of three messages over two pages, then one change of each kind.
fn inbox_script() -> Script {
    Arc::new(|request, port| {
        if let Some(answer) = folders(request, port) {
            return answer;
        }
        let delta = format!("{}/mailFolders/inbox/messages/delta", me(port));
        match (
            request.path(),
            request.target.split('?').nth(1).unwrap_or(""),
        ) {
            ("/v1.0/me/mailFolders/inbox/messages/delta", query) if query.contains("select") => {
                ok(json!({
                    "value": [ entry("G1", 1, true), entry("G2", 2, false) ],
                    "@odata.nextLink": format!("{delta}?$skiptoken=page2"),
                }))
            }
            (_, "$skiptoken=page2") => ok(json!({
                "value": [ entry("G3", 3, false) ],
                "@odata.deltaLink": format!("{delta}?$deltatoken=d1"),
            })),
            (_, "$deltatoken=d1") => ok(json!({
                "value": [ entry("G4", 4, false), entry("G2", 2, true), removed("G3") ],
                "@odata.deltaLink": format!("{delta}?$deltatoken=d2"),
            })),
            (_, "$deltatoken=d2") => ok(json!({
                "value": [],
                "@odata.deltaLink": format!("{delta}?$deltatoken=d2"),
            })),
            (path, _) if path.ends_with("/$value") => {
                let n: u32 = path
                    .trim_end_matches("/$value")
                    .rsplit('G')
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                Answer {
                    status: "200 OK",
                    headers: String::new(),
                    body: mime(n),
                }
            }
            _ => status("404 Not Found", r#"{"error":{"code":"ErrorItemNotFound"}}"#),
        }
    })
}

// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folders_are_listed_with_their_children_and_the_well_known_ones_get_roles() {
    let (port, seen) = serve(inbox_script()).await;
    let mut it = account(port).await;
    let folders = listed(&mut it).await;

    let mut paths: Vec<&str> = folders.iter().map(|f| f.path.as_str()).collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            "Archive",
            "INBOX",
            "INBOX/Receipts",
            "Projects",
            "Projects/2026",
            "Sent Items"
        ],
        "the hidden folder is left out, and the second page and the children are followed"
    );
    let sent = folders.iter().find(|f| f.path == "Sent Items").unwrap();
    assert_eq!(sent.special, Some(SpecialUse::Sent));

    let caps: AccountCaps = stored_caps(&it.store)
        .await
        .expect("capabilities were written");
    assert_eq!(caps.folders.path(MailboxRole::Sent), Some("Sent Items"));
    assert_eq!(caps.folders.path(MailboxRole::Archive), Some("Archive"));
    assert_eq!(
        caps.observed_at,
        now(),
        "the listing dates the capabilities"
    );
    for request in seen.lock().unwrap().iter() {
        assert_eq!(
            request.header("authorization"),
            Some("Bearer graph-token"),
            "{}",
            request.target
        );
    }
}

/// What the rest of mailo needs of a Graph listing before anything else: one inbox, under the
/// name every protocol here gives it, with its role, wherever Graph's display name for it is in
/// another language.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_inbox_is_listed_as_inbox_with_its_role_whatever_it_is_called() {
    let script: Script = Arc::new(|request: &Request, port: u16| {
        // The same mailbox with the inbox's display name in German.
        if request.path() == "/v1.0/me/mailFolders" {
            return ok(json!({
                "value": [
                    { "id": "ID-INBOX", "displayName": "Posteingang", "childFolderCount": 0, "isHidden": false },
                    { "id": "ID-SENT", "displayName": "Gesendete Elemente", "childFolderCount": 0, "isHidden": false },
                ],
            }));
        }
        folders(request, port)
            .unwrap_or_else(|| status("404 Not Found", r#"{"error":{"code":"ErrorItemNotFound"}}"#))
    });
    let (port, _seen) = serve(script).await;
    let mut it = account(port).await;
    let folders = listed(&mut it).await;

    let inboxes: Vec<&Folder> = folders
        .iter()
        .filter(|f| f.special == Some(SpecialUse::Inbox))
        .collect();
    assert_eq!(inboxes.len(), 1, "{folders:?}");
    assert_eq!(inboxes[0].path, "INBOX");
    assert!(
        folders.iter().all(|f| f.path != "Posteingang"),
        "{folders:?}"
    );
    let sent = folders
        .iter()
        .find(|f| f.path == "Gesendete Elemente")
        .expect("the sent folder");
    assert_eq!(sent.special, Some(SpecialUse::Sent));

    let caps: AccountCaps = stored_caps(&it.store)
        .await
        .expect("capabilities were written");
    assert_eq!(caps.folders.path(MailboxRole::Inbox), Some("INBOX"));
    assert_eq!(
        caps.folders.path(MailboxRole::Sent),
        Some("Gesendete Elemente")
    );
}

/// A Graph listing with no inbox, because the well-known `inbox` would not answer, is said and
/// not kept, as an IMAP one is: kept, it read as an account with nothing in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_graph_listing_with_no_inbox_is_an_error_and_nothing_is_kept() {
    let script: Script = Arc::new(|request: &Request, port: u16| {
        if request.path() == "/v1.0/me/mailFolders/inbox" {
            return status("404 Not Found", r#"{"error":{"code":"ErrorItemNotFound"}}"#);
        }
        folders(request, port)
            .unwrap_or_else(|| status("404 Not Found", r#"{"error":{"code":"ErrorItemNotFound"}}"#))
    });
    let (port, _seen) = serve(script).await;
    let mut it = account(port).await;

    let refused = it
        .engine
        .refresh_folders(&CancellationToken::new(), now())
        .await;
    assert!(
        matches!(refused, Err(mail_core::runtime::RuntimeError::NoInbox)),
        "{refused:?}"
    );
    assert!(
        in_read!(it.store, |reader| mail_store::folder::list(
            &mut reader,
            &acct_account()
        )
        .await
        .unwrap()
        .is_empty()),
        "a listing with no inbox was kept"
    );
}

/// Capabilities stored when Graph was polled every minute are asked again on the next pass,
/// not a day later, and the listing sets the interval its folders allow; after that they are
/// not asked again until the day is out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interval_stored_when_graph_polled_every_minute_is_asked_again_at_once() {
    let (port, _seen) = serve(inbox_script()).await;
    let minute = AccountCaps {
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(60),
        },
        observed_at: now(),
        ..caps()
    };
    let mut it = account_with(port, minute).await;
    assert!(
        it.engine.caps_are_stale(now()).await,
        "a minute, for six folders"
    );
    it.engine
        .refresh_folders(&CancellationToken::new(), now())
        .await
        .unwrap();

    let stored: AccountCaps = stored_caps(&it.store).await.unwrap();
    assert_eq!(
        stored.watch,
        WatchMode::Poll {
            every: presets::graph_poll_every(6)
        }
    );
    assert_eq!(
        stored.watch,
        WatchMode::Poll {
            every: presets::GRAPH_POLL_EVERY
        }
    );
    assert!(
        !it.engine.caps_are_stale(now()).await,
        "settled by one refresh"
    );
    let next = engine(port, stored, &it.store);
    assert!(
        !next.caps_are_stale(now()).await,
        "and the next pass agrees"
    );
    assert!(
        next.caps_are_stale(now() + SignedDuration::from_hours(24 * 2))
            .await
    );
}

/// A pass over a folder with a stored delta link asks that link and nothing else: no listing
/// of the folders to find the folder's id, though the reader is new and knows none. A pass
/// every fifteen seconds is then one request a folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_that_resumes_asks_only_its_delta_link() {
    let script: Script = Arc::new(|request: &Request, port: u16| {
        if let Some(answer) = folders(request, port) {
            return answer;
        }
        let delta = format!("{}/mailFolders/ID-PROJECTS/messages/delta", me(port));
        match request.path() {
            "/v1.0/me/mailFolders/ID-PROJECTS/messages/delta" => ok(json!({
                "value": [],
                "@odata.deltaLink": format!("{delta}?$deltatoken=p1"),
            })),
            _ => status("404 Not Found", r#"{"error":{"code":"ErrorItemNotFound"}}"#),
        }
    });
    let (port, seen) = serve(script).await;
    let mut it = account(port).await;
    let projects = MailboxRef {
        account: acct_account(),
        path: "Projects".to_owned(),
    };
    sync(&mut it.engine, &projects).await.unwrap();
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|r| r.path() == "/v1.0/me/mailFolders"),
        "the first pass looks the folder's id up"
    );

    seen.lock().unwrap().clear();
    let mut next = engine(port, caps(), &it.store);
    sync(&mut next, &projects).await.unwrap();
    let asked: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.target.clone())
        .collect();
    assert_eq!(
        asked,
        ["/v1.0/me/mailFolders/ID-PROJECTS/messages/delta?$deltatoken=p1"],
        "one request, the stored link"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_sync_follows_the_pages_and_keeps_the_delta_link() {
    let (port, seen) = serve(inbox_script()).await;
    let mut it = account(port).await;
    let report = sync(&mut it.engine, &inbox()).await.unwrap();

    assert_eq!(report.headers_fetched, 3);
    assert_eq!(report.arrived.len(), 3);
    let first = held(&it.store, 1).await.expect("message 1 is stored");
    assert_eq!(first.subject, "message 1");
    assert_eq!(first.read, ReadState::Read, "the delta's isRead is applied");
    assert_eq!(
        first.body,
        Body::Absent,
        "headers first; bodies behind them"
    );
    assert_eq!(first.mailbox, MailboxRole::Inbox);
    assert_eq!(held(&it.store, 2).await.unwrap().read, ReadState::Unread);
    assert_eq!(
        cursor(&it.store, &inbox()).await,
        Some(SyncCursor::Graph {
            delta_link: format!(
                "{}/mailFolders/inbox/messages/delta?$deltatoken=d1",
                me(port)
            ),
        })
    );

    let deltas = delta_requests(&seen);
    assert_eq!(deltas.len(), 2);
    assert!(
        deltas[0].target.contains("select=") && !deltas[0].target.contains("expand"),
        "the first request names what it wants, and nothing a delta refuses: {}",
        deltas[0].target
    );
    assert_eq!(
        deltas[0].header("prefer"),
        Some("odata.maxpagesize=100"),
        "pages are sized"
    );
    let batches: Vec<Request> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.path() == "/v1.0/$batch")
        .cloned()
        .collect();
    let asked: usize = batches
        .iter()
        .map(|batch| batch.json()["requests"].as_array().unwrap().len())
        .sum();
    assert_eq!(batches.len(), 2, "a page's properties in one batch");
    assert_eq!(asked, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_sync_takes_what_is_new_what_changed_and_what_left() {
    let (port, _seen) = serve(inbox_script()).await;
    let mut it = account(port).await;
    sync(&mut it.engine, &inbox()).await.unwrap();
    let report = sync(&mut it.engine, &inbox()).await.unwrap();

    assert_eq!(report.headers_fetched, 1, "only message 4 is new");
    let answer = held(&it.store, 4).await.expect("message 4 is stored");
    assert!(
        answer
            .in_reply_to
            .as_ref()
            .is_some_and(|parent| parent.as_str().contains("m1@example.test")),
        "the threading header Graph keeps as an extended property: {:?}",
        answer.in_reply_to
    );
    assert_eq!(
        held(&it.store, 2).await.unwrap().read,
        ReadState::Read,
        "read on another device"
    );
    assert!(
        held(&it.store, 3).await.is_none(),
        "removed from the only folder that held it"
    );
    assert!(matches!(
        cursor(&it.store, &inbox()).await,
        Some(SyncCursor::Graph { delta_link }) if delta_link.ends_with("d2")
    ));

    // And a pass with nothing to report changes nothing.
    let quiet = sync(&mut it.engine, &inbox()).await.unwrap();
    assert_eq!(quiet.headers_fetched, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bodies_arrive_as_the_messages_own_mime_smallest_first() {
    let (port, seen) = serve(inbox_script()).await;
    let mut it = account(port).await;
    let cancel = CancellationToken::new();
    sync(&mut it.engine, &inbox()).await.unwrap();
    let mut report = SyncReport::default();
    it.engine
        .fetch_bodies(&inbox(), &cancel, now(), 100, &mut report)
        .await
        .unwrap();
    assert_eq!(report.bodies_fetched, 3);

    let first = held(&it.store, 1).await.unwrap();
    let Body::Present { text, .. } = &first.body else {
        panic!("{:?}", first.body)
    };
    assert!(
        text.as_deref()
            .unwrap_or("")
            .contains("the body of message 1"),
        "{text:?}"
    );
    let fetched: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.path().ends_with("/$value"))
        .map(|r| r.path().to_owned())
        .collect();
    assert_eq!(
        fetched.last().map(String::as_str),
        Some("/v1.0/me/messages/G2/$value"),
        "the 900 KB message waits for the small ones: {fetched:?}"
    );
}

/// Queue `intent` as the window would, with an empty undo.
async fn queue(store: &Store, intent: RemoteIntent) {
    in_write!(store, |write| mail_core::write::enqueue(
        &mut write,
        &acct_account(),
        intent,
        &Patch {
            id: ChangeId::generate(),
            changes: Vec::new(),
        },
        None,
        now(),
    )
    .await
    .unwrap()
    .expect("queued"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn marking_read_here_patches_is_read_there() {
    let (port, seen) = serve(Arc::new(|request, port| {
        if request.method == "PATCH" {
            return ok(json!({ "id": "G1" }));
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;
    let cancel = CancellationToken::new();
    sync(&mut it.engine, &inbox()).await.unwrap();
    let message = held(&it.store, 2).await.unwrap();
    queue(
        &it.store,
        RemoteIntent::SetFlags {
            messages: vec![message.id],
            read: Some(ReadState::Read),
            star: Some(Star::Starred),
        },
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);

    let patches: Vec<Request> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.method == "PATCH")
        .cloned()
        .collect();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].path(), "/v1.0/me/messages/G2");
    assert_eq!(
        patches[0].json(),
        json!({ "isRead": true, "flag": { "flagStatus": "flagged" } })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_takes_the_new_id_graph_gives_the_message() {
    let (port, seen) = serve(Arc::new(|request, port| {
        if request.method == "POST" && request.path().ends_with("/move") {
            return Answer {
                status: "201 Created",
                headers: String::new(),
                body: json!({ "id": "G2-ARCHIVED", "parentFolderId": "ID-ARCHIVE" }).to_string(),
            };
        }
        if request.method == "PATCH" {
            return ok(json!({}));
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;
    let cancel = CancellationToken::new();
    it.engine
        .refresh_folders(&CancellationToken::new(), now())
        .await
        .unwrap();
    sync(&mut it.engine, &inbox()).await.unwrap();
    let message = held(&it.store, 2).await.unwrap();
    queue(
        &it.store,
        RemoteIntent::SetMailbox {
            messages: vec![message.id],
            role: MailboxRole::Archive,
        },
    )
    .await;
    it.engine.drain_outbox(&cancel, now()).await.unwrap();

    let moved = seen
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.path().ends_with("/move"))
        .cloned()
        .expect("a move was asked for");
    assert_eq!(moved.path(), "/v1.0/me/messages/G2/move");
    assert_eq!(moved.json(), json!({ "destinationId": "archive" }));
    assert_eq!(
        addresses(&it.store, message.id).await,
        vec![RemoteRef::Graph {
            mailbox: "Archive".to_owned(),
            id: "G2-ARCHIVED".to_owned(),
        }],
        "the message is addressed where it now is"
    );

    // So the next change goes to the new id, not the one that no longer exists.
    queue(
        &it.store,
        RemoteIntent::SetFlags {
            messages: vec![message.id],
            read: Some(ReadState::Read),
            star: None,
        },
    )
    .await;
    it.engine.drain_outbox(&cancel, now()).await.unwrap();
    let patched = seen
        .lock()
        .unwrap()
        .iter()
        .rfind(|r| r.method == "PATCH")
        .cloned()
        .unwrap();
    assert_eq!(patched.path(), "/v1.0/me/messages/G2-ARCHIVED");
}

/// A copy is `POST …/copy` into the folder's id, and the copy Graph makes, a message with an id of
/// its own, is kept as one more address of the message copied: the original stays where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_posts_the_copy_and_keeps_the_original_and_the_copy() {
    let (port, seen) = serve(Arc::new(|request, port| {
        if request.method == "POST" && request.path().ends_with("/copy") {
            return Answer {
                status: "201 Created",
                headers: String::new(),
                body: json!({ "id": "G2-COPY", "parentFolderId": "ID-PROJECTS" }).to_string(),
            };
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;
    let cancel = CancellationToken::new();
    it.engine
        .refresh_folders(&CancellationToken::new(), now())
        .await
        .unwrap();
    sync(&mut it.engine, &inbox()).await.unwrap();
    let message = held(&it.store, 2).await.unwrap();
    let before = addresses(&it.store, message.id).await;
    let projects = Label {
        id: LabelId::generate(),
        account: acct_account(),
        name: "Projects".to_owned(),
        color: None,
        origin: LabelOrigin::Provider,
    };
    in_write!(it.store, |write| mail_core::write::apply(
        &mut write,
        &acct_account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::LabelUpsert(projects.clone())],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
    queue(
        &it.store,
        RemoteIntent::Copy {
            messages: vec![message.id],
            label: projects.id,
        },
    )
    .await;
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 1, "{:?}", drained.needs_attention);

    let copies: Vec<Request> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.method == "POST" && r.path().ends_with("/copy"))
        .cloned()
        .collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].path(), "/v1.0/me/messages/G2/copy");
    assert_eq!(copies[0].json(), json!({ "destinationId": "ID-PROJECTS" }));
    let mut want = before.clone();
    want.push(RemoteRef::Graph {
        mailbox: "Projects".to_owned(),
        id: "G2-COPY".to_owned(),
    });
    let mut after = addresses(&it.store, message.id).await;
    after.sort_by_key(|r| format!("{r:?}"));
    want.sort_by_key(|r| format!("{r:?}"));
    assert_eq!(after, want, "the original and its copy, one message");
    assert!(
        !seen
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.path().ends_with("/move")),
        "a copy moved the message"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_move_queued_before_the_first_went_uses_the_id_the_first_returned() {
    // Graph gives a moved message a new id, and the old one then names nothing. Both moves are
    // queued before either is sent, so only addressing each as it leaves finds the new one.
    let (port, seen) = serve(Arc::new(|request, port| {
        if request.method == "POST" && request.path().ends_with("/move") {
            let id = if request.path().contains("/G2/") {
                "G2-ARCHIVED"
            } else {
                "G2-TRASHED"
            };
            return Answer {
                status: "201 Created",
                headers: String::new(),
                body: json!({ "id": id }).to_string(),
            };
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;
    let cancel = CancellationToken::new();
    it.engine
        .refresh_folders(&CancellationToken::new(), now())
        .await
        .unwrap();
    sync(&mut it.engine, &inbox()).await.unwrap();
    let message = held(&it.store, 2).await.unwrap();
    for role in [MailboxRole::Archive, MailboxRole::Trash] {
        queue(
            &it.store,
            RemoteIntent::SetMailbox {
                messages: vec![message.id],
                role,
            },
        )
        .await;
    }
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();
    assert_eq!(drained.outbox_settled, 2, "{:?}", drained.needs_attention);

    let moves: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.path().ends_with("/move"))
        .map(|r| r.path().to_owned())
        .collect();
    assert_eq!(
        moves,
        vec![
            "/v1.0/me/messages/G2/move".to_owned(),
            "/v1.0/me/messages/G2-ARCHIVED/move".to_owned(),
        ]
    );
    assert!(
        matches!(
            addresses(&it.store, message.id).await.as_slice(),
            [RemoteRef::Graph { id, .. }] if id == "G2-TRASHED"
        ),
        "{:?}",
        addresses(&it.store, message.id).await
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn throttling_waits_as_long_as_graph_asks() {
    let (port, _seen) = serve(Arc::new(|request, port| {
        if request.path().ends_with("/messages/delta") {
            return Answer {
                status: "429 Too Many Requests",
                headers: "retry-after: 7\r\n".to_owned(),
                body: r#"{"error":{"code":"ApplicationThrottled","message":"slow down"}}"#
                    .to_owned(),
            };
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;
    let e = sync(&mut it.engine, &inbox()).await.expect_err("throttled");
    assert_eq!(e.retry(), Retry::After(std::time::Duration::from_secs(7)));
    assert!(e.to_string().contains("ApplicationThrottled"), "{e}");
    assert_eq!(cursor(&it.store, &inbox()).await, None, "no place kept");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_token_is_renewed_once_with_both_graph_permissions() {
    // Graph takes only the renewed token; the issuer mints it.
    let (port, seen) = serve(Arc::new(|request, port| {
        if request.header("authorization") != Some("Bearer renewed") {
            return status(
                "401 Unauthorized",
                r#"{"error":{"code":"InvalidAuthenticationToken"}}"#,
            );
        }
        inbox_script()(request, port)
    }))
    .await;
    let (issuer, asked) = serve(Arc::new(|_, _| {
        ok(json!({ "access_token": "renewed", "token_type": "Bearer", "expires_in": 3600 }))
    }))
    .await;
    let registration = OAuthClient {
        endpoints: mail_auth::oauth::Endpoints::parse(
            &format!("http://127.0.0.1:{issuer}/authorize"),
            &format!("http://127.0.0.1:{issuer}/token"),
        )
        .unwrap(),
        ..mail_auth::clients::entry(&OAuthIssuer::Microsoft, "client-id", None).unwrap()
    };
    let it = account(port).await;
    let renewal = OAuthTokens::new(
        acct_account(),
        &plan(),
        registration,
        it.secrets.clone(),
        Held::new(token("sign-in")),
    )
    .with_clock(Arc::new(now));
    let mut engine = engine_with(port, caps(), &it.store, Arc::new(renewal));
    let report = sync(&mut engine, &inbox())
        .await
        .expect("the renewed token is accepted");
    assert_eq!(report.headers_fetched, 3);

    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "renewed once");
    let form: Vec<(String, String)> = url::form_urlencoded::parse(asked[0].body.as_bytes())
        .into_owned()
        .collect();
    let scope = form
        .iter()
        .find(|(k, _)| k == "scope")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    assert!(
        scope.contains(mail_domain::providers::graph().write_scope.as_str())
            && scope.contains(mail_domain::providers::graph().send_scope.as_str()),
        "one token for reading and sending: {scope}"
    );
    let stored = it
        .secrets
        .blocking_get(&key(mail_auth::Slot::OutgoingPassword))
        .unwrap();
    assert!(matches!(stored, Credential::OAuth { ref access, .. } if access.expose() == "renewed"));
    let first = seen.lock().unwrap()[0].clone();
    assert_eq!(first.header("authorization"), Some("Bearer graph-token"));
}

fn graph_at(mailbox: &str, id: &str) -> RemoteRef {
    RemoteRef::Graph {
        mailbox: mailbox.to_owned(),
        id: id.to_owned(),
    }
}

/// The addresses the store holds in the inbox.
async fn held_in_inbox(store: &Store) -> Vec<RemoteRef> {
    in_read!(store, |reader| mail_store::remote::held_in(
        &mut reader,
        &inbox()
    )
    .await
    .unwrap())
}

/// Every page is kept as it comes with the link to the next, so a first sync that is stopped
/// goes on from the page it had reached.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_sync_that_fails_on_its_second_page_goes_on_from_it() {
    let down = Arc::new(Mutex::new(true));
    let failing = down.clone();
    let (port, seen) = serve(Arc::new(move |request, port| {
        if request.target.ends_with("skiptoken=page2") && *failing.lock().unwrap() {
            return status("503 Service Unavailable", "{}");
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;

    sync(&mut it.engine, &inbox()).await.expect_err("page two");
    assert!(held(&it.store, 1).await.is_some(), "the first page is kept");
    assert!(held(&it.store, 3).await.is_none());

    *down.lock().unwrap() = false;
    seen.lock().unwrap().clear();
    let report = sync(&mut it.engine, &inbox()).await.unwrap();
    assert_eq!(report.headers_fetched, 1, "only what page two brings");
    assert_eq!(
        delta_requests(&seen).len(),
        1,
        "page one is not asked again"
    );
    assert_eq!(held_in_inbox(&it.store).await.len(), 3);
}

/// A link Graph has forgotten (`410`) starts the folder over: what it names again is the same
/// message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forgotten_link_starts_the_folder_over_and_keeps_the_mail() {
    let forgotten = Arc::new(Mutex::new(false));
    let forgets = forgotten.clone();
    let (port, _seen) = serve(Arc::new(move |request, port| {
        let forgotten = *forgets.lock().unwrap();
        if forgotten && request.target.ends_with("deltatoken=d1") {
            return status("410 Gone", r#"{"error":{"code":"SyncStateNotFound"}}"#);
        }
        if forgotten && request.target.contains("messages/delta?") {
            let delta = format!("{}/mailFolders/inbox/messages/delta", me(port));
            return ok(json!({
                "value": [ entry("G1", 1, true), entry("G2", 2, true) ],
                "@odata.deltaLink": format!("{delta}?$deltatoken=d9"),
            }));
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;
    sync(&mut it.engine, &inbox()).await.unwrap();
    let before = held(&it.store, 1).await.unwrap().id;
    *forgotten.lock().unwrap() = true;

    sync(&mut it.engine, &inbox()).await.unwrap();

    let mut at = held_in_inbox(&it.store).await;
    at.sort_by_key(|remote| format!("{remote:?}"));
    assert_eq!(at, [graph_at("INBOX", "G1"), graph_at("INBOX", "G2")]);
    assert_eq!(held(&it.store, 1).await.unwrap().id, before, "one message");
    assert!(matches!(
        cursor(&it.store, &inbox()).await,
        Some(SyncCursor::Graph { delta_link }) if delta_link.ends_with("d9")
    ));
}

/// What the new listing does not name was deleted while the link was expired.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_was_deleted_while_the_link_was_expired_does_not_stay_listed() {
    let forgotten = Arc::new(Mutex::new(false));
    let forgets = forgotten.clone();
    let (port, _seen) = serve(Arc::new(move |request, port| {
        let forgotten = *forgets.lock().unwrap();
        if forgotten && request.target.ends_with("deltatoken=d1") {
            return status("410 Gone", r#"{"error":{"code":"SyncStateNotFound"}}"#);
        }
        if forgotten && request.target.contains("messages/delta?") {
            let delta = format!("{}/mailFolders/inbox/messages/delta", me(port));
            return ok(json!({
                "value": [ entry("G1", 1, true) ],
                "@odata.deltaLink": format!("{delta}?$deltatoken=d9"),
            }));
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;
    sync(&mut it.engine, &inbox()).await.unwrap();
    assert!(held(&it.store, 2).await.is_some());
    *forgotten.lock().unwrap() = true;

    sync(&mut it.engine, &inbox()).await.unwrap();

    assert!(held(&it.store, 1).await.is_some());
    assert!(held(&it.store, 2).await.is_none(), "still listed");
}

/// The sizes Graph gave with the headers are the store's, so a body pass by an engine that saw
/// none of them still takes the small ones first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_engine_still_fetches_the_smallest_bodies_first() {
    let (port, seen) = serve(inbox_script()).await;
    let mut it = account(port).await;
    sync(&mut it.engine, &inbox()).await.unwrap();

    let mut report = SyncReport::default();
    engine(port, caps(), &it.store)
        .fetch_bodies(&inbox(), &CancellationToken::new(), now(), 3, &mut report)
        .await
        .unwrap();
    let fetched: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|r| r.path().strip_suffix("/$value").map(str::to_owned))
        .collect();
    assert_eq!(fetched.len(), 3);
    assert_eq!(
        fetched[2], "/v1.0/me/messages/G2",
        "the 900 KB message waits"
    );
}

/// A move Graph refuses part way stands for the messages it had moved, and is undone here only
/// for the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_refused_part_way_keeps_what_was_moved() {
    let (port, _seen) = serve(Arc::new(|request, port| {
        if request.method == "POST" && request.path().ends_with("/move") {
            return if request.path().contains("/G1/") {
                Answer {
                    status: "201 Created",
                    headers: String::new(),
                    body: json!({ "id": "G1-ARCHIVED" }).to_string(),
                }
            } else {
                status(
                    "403 Forbidden",
                    r#"{"error":{"code":"ErrorAccessDenied","message":"no"}}"#,
                )
            };
        }
        inbox_script()(request, port)
    }))
    .await;
    let mut it = account(port).await;
    it.engine
        .refresh_folders(&CancellationToken::new(), now())
        .await
        .unwrap();
    sync(&mut it.engine, &inbox()).await.unwrap();
    let one = held(&it.store, 1).await.unwrap().id;
    let two = held(&it.store, 2).await.unwrap().id;
    queue(
        &it.store,
        RemoteIntent::SetMailbox {
            messages: vec![one, two],
            role: MailboxRole::Archive,
        },
    )
    .await;

    let cancel = CancellationToken::new();
    let drained = it.engine.drain_outbox(&cancel, now()).await.unwrap();

    assert!(!drained.needs_attention.is_empty(), "the refusal is said");
    assert_eq!(
        addresses(&it.store, one).await,
        [graph_at("Archive", "G1-ARCHIVED")]
    );
    assert_eq!(addresses(&it.store, two).await, [graph_at("INBOX", "G2")]);
}

// ---------------------------------------------------------------------------------------------
// Searching the server.

/// A mailbox that answers a search of every folder with message 7, in Archive, and a next page.
fn search_script() -> Script {
    Arc::new(|request, port| {
        if let Some(answer) = folders(request, port) {
            return answer;
        }
        if request.path() == "/v1.0/me/messages" {
            let mut hit = entry("S7", 7, true);
            hit["parentFolderId"] = json!("ID-ARCHIVE");
            let mut hidden = entry("S8", 8, false);
            hidden["parentFolderId"] = json!("ID-HIDDEN");
            return ok(json!({
                "value": [ hit, hidden ],
                "@odata.nextLink": format!("{}/messages?$skiptoken=next", me(port)),
            }));
        }
        status("404 Not Found", r#"{"error":{"code":"ErrorItemNotFound"}}"#)
    })
}

fn searches(seen: &Seen) -> Vec<Request> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|r| r.path() == "/v1.0/me/messages")
        .cloned()
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_of_the_server_is_a_search_query_whose_hits_are_kept_as_headers_once() {
    let (port, seen) = serve(search_script()).await;
    let it = account(port).await;
    let words = Filter::And(vec![
        Filter::From(TextMatch::Contains("ada".to_owned())),
        Filter::Text(TextMatch::Contains("message".to_owned())),
    ]);
    let Searched::Found(hits) = it.engine.search_graph(&words, now()).await.unwrap() else {
        panic!("the search was not asked");
    };
    assert_eq!((hits.messages.len(), hits.fetched, hits.more), (1, 1, 1));

    let asked = searches(&seen);
    assert_eq!(asked.len(), 1);
    let query = asked[0].target.split_once('?').unwrap().1.to_owned();
    assert!(query.contains("%24search="), "{query}");
    assert!(
        !query.contains("orderby"),
        "never $orderby with $search: {query}"
    );
    assert!(!query.contains("&%24filter="), "never both: {query}");
    assert!(query.contains("%24top=50"), "{query}");
    assert_eq!(asked[0].header("authorization"), Some("Bearer graph-token"));

    let seven = held(&it.store, 7).await.unwrap();
    assert_eq!(
        seven.body,
        Body::Absent,
        "headers only, from the search's own answer"
    );
    assert_eq!(seven.subject, "message 7");
    assert_eq!(seven.read, ReadState::Read);
    assert_eq!(
        addresses(&it.store, seven.id).await,
        vec![graph_at("Archive", "S7")],
        "kept under the folder Graph says it is in"
    );
    assert!(
        held(&it.store, 8).await.is_none(),
        "a hidden folder's message stays there"
    );
    assert_eq!(
        in_read!(it.store, |reader| mail_store::message::found_in(
            &mut reader,
            &[seven.thread]
        )
        .await
        .unwrap()),
        vec![seven.thread]
    );
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|r| !r.path().ends_with("/$value")),
        "no body was fetched"
    );

    // Again: held, so nothing new, and nothing twice.
    let Searched::Found(again) = it.engine.search_graph(&words, now()).await.unwrap() else {
        panic!("the search was not asked");
    };
    assert_eq!((again.messages, again.fetched), (hits.messages, 0));
    assert_eq!(seed::count(&it.store, seed::Table::Message).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn state_alone_is_a_filter_and_state_with_words_is_not_asked() {
    let (port, seen) = serve(search_script()).await;
    let it = account(port).await;
    let unread = Filter::Read(ReadState::Unread);
    assert!(matches!(
        it.engine.search_graph(&unread, now()).await.unwrap(),
        Searched::Found(_)
    ));
    let query = searches(&seen)[0].target.clone();
    assert!(query.contains("%24filter=isRead+eq+false"), "{query}");
    assert!(!query.contains("%24search"), "{query}");

    let mixed = Filter::And(vec![
        unread,
        Filter::Text(TextMatch::Contains("lunch".to_owned())),
    ]);
    let said = it.engine.search_graph(&mixed, now()).await.unwrap();
    assert!(matches!(said, Searched::Unsaid(_)), "{said:?}");
    assert_eq!(searches(&seen).len(), 1, "nothing was sent for it");
}
