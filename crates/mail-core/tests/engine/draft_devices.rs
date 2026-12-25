//! Two devices on one account, passing a draft back and forth: the same cases for every server
//! that keeps drafts. IMAP's is `server_drafts`'s, JMAP's is `jmap_fake`, and Graph's is here.
//! Graph's is written from Microsoft's description of it, not from a tenant.

use crate::fixture::{IDENTITY, acct_account, now};
use crate::jmap_fake;
use crate::server_drafts::{self, Shared, identity, keep, save, texts, words};
use base64::Engine as _;
use mail_auth::{Credential, Held, SecretText};
use mail_core::Store;
use mail_core::fixtures::{in_write, seed};
use mail_core::runtime::{GraphEngine, ImapEngine, JmapEngine, SyncReport};
use mail_domain::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Imap,
    Jmap,
    Graph,
}

const EVERY: [Kind; 3] = [Kind::Imap, Kind::Jmap, Kind::Graph];

/// One message the Graph mailbox holds.
#[derive(Debug, Clone)]
struct Message {
    id: String,
    change: u32,
    raw: Vec<u8>,
    drafts: bool,
    /// Marked as made only to be sent.
    sending: bool,
}

#[derive(Debug, Default)]
struct Mailbox {
    held: Vec<Message>,
    next: u32,
    uploads: usize,
    /// The next upload is kept, and the connection dropped before it is answered.
    lose_answer: bool,
    /// An uploaded message is given a `Message-ID` of the server's own.
    renames: bool,
    /// Every request about a draft that did not ask for immutable ids.
    mutable: Vec<String>,
}

type Graphs = Arc<Mutex<Mailbox>>;

fn header_of(raw: &[u8], name: &str) -> Option<String> {
    String::from_utf8_lossy(raw).lines().find_map(|line| {
        let (at, value) = line.split_once(':')?;
        at.eq_ignore_ascii_case(name)
            .then(|| value.trim().to_owned())
    })
}

/// What the mailbox says to `method` of `target`: a status and a body, or `None` to hang up.
fn graph_answer(
    mailbox: &mut Mailbox,
    method: &str,
    target: &str,
    body: &[u8],
) -> Option<(&'static str, Vec<u8>)> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let rest = path.trim_start_matches("/v1.0/me/");
    let ok = |value: Value| Some(("200 OK", value.to_string().into_bytes()));
    let gone = || {
        Some((
            "404 Not Found",
            br#"{"error":{"code":"ErrorItemNotFound"}}"#.to_vec(),
        ))
    };
    let folder =
        |id: &str, name: &str| json!({ "id": id, "displayName": name, "childFolderCount": 0 });
    match (method, rest.split('/').collect::<Vec<_>>().as_slice()) {
        ("GET", ["mailFolders"]) => ok(json!({ "value": [
            folder("ID-inbox", "Inbox"),
            folder("ID-drafts", "Drafts"),
            folder("ID-deleteditems", "Deleted Items"),
        ] })),
        ("GET", ["mailFolders", name @ ("inbox" | "drafts" | "deleteditems")]) => {
            ok(json!({ "id": format!("ID-{name}") }))
        }
        ("GET", ["mailFolders", "drafts", "messages"]) => {
            let value: Vec<Value> = mailbox
                .held
                .iter()
                .filter(|message| message.drafts)
                .map(|message| {
                    let mut item = json!({
                        "id": message.id,
                        "changeKey": format!("c{}", message.change),
                        "isDraft": true,
                        "internetMessageId": header_of(&message.raw, "Message-ID"),
                    });
                    if message.sending {
                        item["singleValueExtendedProperties"] =
                            json!([{ "id": "mailoSending", "value": "1" }]);
                    }
                    item
                })
                .collect();
            ok(json!({ "value": value }))
        }
        ("GET", ["messages", id, "$value"]) => {
            match mailbox.held.iter().find(|message| message.id == *id) {
                Some(message) => Some(("200 OK", message.raw.clone())),
                None => gone(),
            }
        }
        ("GET", ["messages", id]) if query.contains("changeKey") => {
            match mailbox.held.iter().find(|message| message.id == *id) {
                Some(message) => ok(json!({
                    "changeKey": format!("c{}", message.change),
                    "isDraft": true,
                })),
                None => gone(),
            }
        }
        ("POST", ["messages"]) => {
            let mut raw = base64::engine::general_purpose::STANDARD
                .decode(body)
                .unwrap();
            mailbox.next += 1;
            mailbox.uploads += 1;
            let id = format!("AAMk{}", mailbox.next);
            if mailbox.renames
                && let Some(was) = header_of(&raw, "Message-ID")
            {
                raw = String::from_utf8(raw)
                    .unwrap()
                    .replace(&was, &format!("<{id}@graph.example.test>"))
                    .into_bytes();
            }
            mailbox.held.push(Message {
                id: id.clone(),
                change: 1,
                raw,
                drafts: true,
                sending: false,
            });
            if std::mem::take(&mut mailbox.lose_answer) {
                return None;
            }
            ok(json!({ "id": id, "changeKey": "c1" }))
        }
        ("POST", ["messages", id, "move"]) => {
            match mailbox.held.iter_mut().find(|message| message.id == *id) {
                Some(message) => {
                    message.drafts = false;
                    ok(json!({ "id": id }))
                }
                None => gone(),
            }
        }
        _ => gone(),
    }
}

async fn serve_graph(mailbox: Graphs) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let mailbox = mailbox.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(sock);
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let (mut length, mut immutable) = (0, false);
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).await.unwrap();
                    let header = header.trim_end().to_ascii_lowercase();
                    if header.is_empty() {
                        break;
                    }
                    if let Some(value) = header.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    immutable |= header == "prefer: idtype=\"immutableid\"";
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).await.unwrap();
                let mut words = line.split_whitespace();
                let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                let answer = {
                    let mut mailbox = mailbox.lock().unwrap();
                    if target.contains("/messages") && !immutable {
                        mailbox.mutable.push(format!("{method} {target}"));
                    }
                    graph_answer(&mut mailbox, method, target, &body)
                };
                let Some((status, body)) = answer else {
                    return;
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let mut sock = reader.into_inner();
                sock.write_all(head.as_bytes()).await.unwrap();
                sock.write_all(&body).await.unwrap();
            });
        }
    });
    port
}

/// The server both devices are on.
enum Server {
    Imap(Shared, u16, u16),
    Jmap(jmap_fake::Fake),
    Graph(Graphs, u16),
}

enum Engine {
    Imap(Box<ImapEngine>),
    Jmap(Box<JmapEngine>),
    Graph(Box<GraphEngine>),
}

struct Device {
    store: Arc<Store>,
    engine: Engine,
    _dir: tempfile::TempDir,
}

/// An account on `plan`, known to `caps`, with the identity drafts are written from.
async fn stored(plan: &AccountPlan, caps: Option<&AccountCaps>) -> (tempfile::TempDir, Arc<Store>) {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    in_write!(store, |write| mail_store::account::put(
        &mut write,
        &mail_store::account::NewAccount {
            id: &acct_account(),
            plan,
            caps,
            at: now(),
        },
    )
    .await
    .unwrap());
    in_write!(store, |write| mail_store::account::insert_identity(
        &mut write,
        &identity()
    )
    .await
    .unwrap());
    (dir, store)
}

fn held(credential: Credential) -> Arc<Held> {
    Arc::new(Held::new(credential))
}

impl Server {
    async fn start(kind: Kind) -> Self {
        match kind {
            Kind::Imap => {
                let folder = Shared::default();
                let imap = server_drafts::serve_imap(folder.clone(), true).await;
                let smtp = server_drafts::serve_smtp(Arc::default()).await;
                Self::Imap(folder, imap, smtp)
            }
            Kind::Jmap => Self::Jmap(jmap_fake::start().await),
            Kind::Graph => {
                let mailbox = Graphs::default();
                let port = serve_graph(mailbox.clone()).await;
                Self::Graph(mailbox, port)
            }
        }
    }

    async fn device(&self) -> Device {
        match self {
            Self::Imap(_, imap, smtp) => {
                let it = server_drafts::device(*imap, *smtp).await;
                let (store, engine, dir) = it.into_parts();
                Device {
                    store,
                    engine: Engine::Imap(Box::new(engine)),
                    _dir: dir,
                }
            }
            Self::Jmap(fake) => {
                let plan = presets::jmap(
                    jmap_fake::USER,
                    fake.session_url().parse().unwrap(),
                    HttpAuth::Basic,
                )
                .plan;
                let (dir, store) = stored(&plan, None).await;
                let password =
                    Credential::Password(SecretText::new(jmap_fake::PASSWORD.to_owned()));
                let engine =
                    JmapEngine::new(acct_account(), plan, store.clone(), held(password)).unwrap();
                Device {
                    store,
                    engine: Engine::Jmap(Box::new(engine)),
                    _dir: dir,
                }
            }
            Self::Graph(_, port) => {
                let preset = presets::receive_through_graph(presets::microsoft_preset(
                    "me@example.test",
                    now(),
                ));
                let (dir, store) = stored(&preset.plan, Some(&preset.expected_caps)).await;
                let token = Credential::OAuth {
                    access: SecretText::new("graph-token".to_owned()),
                    refresh: SecretText::new("r1".to_owned()),
                    expires_at: jiff::Timestamp::MAX,
                    granted: None,
                };
                let engine = GraphEngine::new(
                    acct_account(),
                    &preset.plan,
                    preset.expected_caps.clone(),
                    store.clone(),
                    held(token),
                )
                .unwrap()
                .at(format!("http://127.0.0.1:{port}/v1.0/me"))
                .with_graph_drafts_awaiting_a_real_account();
                Device {
                    store,
                    engine: Engine::Graph(Box::new(engine)),
                    _dir: dir,
                }
            }
        }
    }

    /// The words of each draft the server holds, in order.
    fn drafts(&self) -> Vec<String> {
        let said = |raw: &[u8]| {
            let parsed = mail_domain::mime::parse(raw).unwrap();
            let text = String::from_utf8_lossy(raw);
            [
                "to be continued",
                "finished by bea",
                "and again by ada",
                "what ada wrote",
                "what bea wrote",
                "changed in place",
            ]
            .into_iter()
            .find(|words| text.contains(words))
            .map_or(parsed.subject, str::to_owned)
        };
        let mut drafts: Vec<String> = match self {
            Self::Imap(folder, ..) => folder
                .lock()
                .unwrap()
                .live()
                .iter()
                .filter(|held| held.flags.iter().any(|f| f == "\\Draft"))
                .map(|held| said(held.body.as_bytes()))
                .collect(),
            Self::Jmap(fake) => {
                let state = fake.state.lock().unwrap();
                state
                    .emails
                    .iter()
                    .filter(|email| email.mailboxes == ["mbD"])
                    .filter(|email| email.keywords.iter().any(|k| k == "$draft"))
                    .filter_map(|email| state.blobs.iter().find(|(b, _)| *b == email.blob))
                    .map(|(_, raw)| said(raw))
                    .collect()
            }
            Self::Graph(mailbox, _) => mailbox
                .lock()
                .unwrap()
                .held
                .iter()
                .filter(|message| message.drafts)
                .map(|message| said(&message.raw))
                .collect(),
        };
        drafts.sort();
        drafts
    }

    /// How many copies have been put up.
    fn uploads(&self) -> usize {
        match self {
            Self::Imap(folder, ..) => server_drafts::uploads(folder),
            Self::Jmap(fake) => fake.calls("Email/import").len(),
            Self::Graph(mailbox, _) => mailbox.lock().unwrap().uploads,
        }
    }

    fn lose_the_next_answer(&self) {
        match self {
            Self::Imap(folder, ..) => folder.lock().unwrap().lose_answer = true,
            Self::Jmap(fake) => fake.state.lock().unwrap().lose_import_answer = true,
            Self::Graph(mailbox, _) => mailbox.lock().unwrap().lose_answer = true,
        }
    }

    /// Put in Drafts what is there only while a message is sent.
    fn hold_a_message_being_sent(&self) {
        let raw = "From: Me <me@example.test>\r\nTo: bea@example.test\r\n\
                   Subject: on its way\r\nMessage-ID: <way@example.test>\r\n\r\ngoodbye\r\n";
        match self {
            // Sent by SMTP: what a server with no Sent folder files in Drafts has no `\Draft`.
            Self::Imap(folder, ..) => {
                let mut folder = folder.lock().unwrap();
                folder.held.push(server_drafts::Held {
                    uid: 90,
                    flags: vec!["\\Seen".to_owned()],
                    body: raw.to_owned(),
                });
                folder.next_uid = 91;
            }
            Self::Jmap(fake) => {
                fake.state.lock().unwrap().deliver(
                    raw.as_bytes(),
                    &["mbD"],
                    &["$draft", "$seen", "mailo-submitting"],
                    "2026-09-01T10:00:00Z",
                );
            }
            Self::Graph(mailbox, _) => mailbox.lock().unwrap().held.push(Message {
                id: "SENDING".to_owned(),
                change: 1,
                raw: raw.as_bytes().to_vec(),
                drafts: true,
                sending: true,
            }),
        }
    }

    /// Graph asked for immutable ids on every request about a message.
    fn asked_as_it_should_be(&self) {
        if let Self::Graph(mailbox, _) = self {
            assert_eq!(mailbox.lock().unwrap().mutable, Vec::<String>::new());
        }
    }
}

impl Device {
    /// The outbox alone, as after a change made before the folder was looked at again.
    async fn drain(&mut self, later: i64) -> SyncReport {
        let cancel = CancellationToken::new();
        let at = now() + jiff::SignedDuration::from_secs(later);
        match &mut self.engine {
            Engine::Imap(engine) => engine.drain_outbox(&cancel, at).await,
            Engine::Jmap(engine) => engine.drain_outbox(&cancel, at).await,
            Engine::Graph(engine) => engine.drain_outbox(&cancel, at).await,
        }
        .unwrap()
    }

    /// One pass over drafts: the folder read, then the outbox.
    async fn pass(&mut self, later: i64) {
        let cancel = CancellationToken::new();
        let at = now() + jiff::SignedDuration::from_secs(later);
        match &mut self.engine {
            Engine::Imap(engine) => engine.sync_drafts(&cancel, at).await,
            Engine::Jmap(engine) => {
                // The mailbox list, which says where Drafts is.
                let mut report = SyncReport::default();
                engine.sync(&cancel, at, 100, &mut report).await.unwrap();
                engine.sync_drafts(&cancel, at).await
            }
            Engine::Graph(engine) => {
                engine.refresh_folders(&cancel, at).await.unwrap();
                engine.sync_drafts(&cancel, at).await
            }
        }
        .unwrap();
        let report = self.drain(later).await;
        assert!(report.needs_attention.is_empty(), "{report:?}");
    }

    /// The one draft held here.
    async fn draft(&self, words: &str) -> Draft {
        let id = texts(&self.store)
            .await
            .into_iter()
            .find(|(_, text)| text == words)
            .unwrap_or_else(|| panic!("no draft says {words:?}"))
            .0;
        let mut read = self.store.read().await.unwrap();
        mail_core::read::draft(&mut read, id)
            .await
            .unwrap()
            .unwrap()
    }

    /// Change `was` to `now` as the composer saves it, and ask for its copy.
    async fn write(&self, was: &str, text: &str) {
        let edited = Draft {
            text: format!("{text}\r\n"),
            ..self.draft(was).await
        };
        save(&self.store, &edited).await;
        keep(&self.store, &edited).await;
    }

    async fn discard(&self, words: &str) {
        let id = self.draft(words).await.id;
        let mut write = self.store.write().await.unwrap();
        mail_core::compose::discard(&mut write, id).await.unwrap();
        write.commit().await.unwrap();
    }

    async fn words(&self) -> Vec<String> {
        words(&texts(&self.store).await)
            .into_iter()
            .map(str::to_owned)
            .collect()
    }
}

/// Two devices on a server of `kind`, the draft written on `ada` brought to `bea`.
async fn passed_on(kind: Kind) -> (Server, Device, Device) {
    let server = Server::start(kind).await;
    let mut ada = server.device().await;
    let mut bea = server.device().await;
    let draft = Draft {
        identity: IDENTITY,
        ..server_drafts::draft()
    };
    save(&ada.store, &draft).await;
    keep(&ada.store, &draft).await;
    ada.pass(0).await;
    bea.pass(0).await;
    assert_eq!(bea.words().await, ["to be continued"], "{kind:?}");
    assert_eq!(bea.draft("to be continued").await.bcc, draft.bcc);
    (server, ada, bea)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_goes_back_and_forth_and_one_copy_stands() {
    for kind in EVERY {
        let (server, mut ada, mut bea) = passed_on(kind).await;
        // Looked at and left as it is: nothing goes up.
        keep(&bea.store, &bea.draft("to be continued").await).await;
        bea.pass(1).await;
        assert_eq!(server.uploads(), 1, "{kind:?}");

        bea.write("to be continued", "finished by bea").await;
        bea.pass(2).await;
        ada.pass(2).await;
        assert_eq!(ada.words().await, ["finished by bea"], "{kind:?}");
        assert_eq!(server.drafts(), ["finished by bea"], "{kind:?}");

        ada.write("finished by bea", "and again by ada").await;
        ada.pass(3).await;
        bea.pass(3).await;
        assert_eq!(bea.words().await, ["and again by ada"], "{kind:?}");
        assert_eq!(server.drafts(), ["and again by ada"], "{kind:?}");
        server.asked_as_it_should_be();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_changed_on_both_devices_becomes_two_and_loses_no_word() {
    for kind in EVERY {
        let (server, mut ada, mut bea) = passed_on(kind).await;
        bea.write("to be continued", "what bea wrote").await;
        bea.pass(1).await;
        let edited = Draft {
            text: "what ada wrote\r\n".to_owned(),
            ..ada.draft("to be continued").await
        };
        save(&ada.store, &edited).await;
        ada.pass(2).await;
        bea.pass(3).await;
        let both = ["what ada wrote", "what bea wrote"];
        assert_eq!(ada.words().await, both, "{kind:?}");
        assert_eq!(bea.words().await, both, "{kind:?}");
        assert_eq!(server.drafts(), both, "{kind:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_discarded_on_one_device_does_not_come_back() {
    for kind in EVERY {
        let (server, mut ada, mut bea) = passed_on(kind).await;
        bea.discard("to be continued").await;
        bea.pass(1).await;
        bea.pass(2).await;
        ada.pass(3).await;
        assert!(bea.words().await.is_empty(), "{kind:?}");
        assert!(ada.words().await.is_empty(), "{kind:?}");
        assert!(server.drafts().is_empty(), "{kind:?}");
        assert_eq!(server.uploads(), 1, "{kind:?}");
        server.asked_as_it_should_be();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_whose_answer_is_lost_does_not_leave_two_copies() {
    for (kind, renames) in [
        (Kind::Imap, false),
        (Kind::Jmap, false),
        (Kind::Graph, false),
        // Whether Graph keeps the `Message-ID` is not documented.
        (Kind::Graph, true),
    ] {
        let server = Server::start(kind).await;
        if let Server::Graph(mailbox, _) = &server {
            mailbox.lock().unwrap().renames = renames;
        }
        let mut it = server.device().await;
        let draft = server_drafts::draft();
        save(&it.store, &draft).await;
        // Once so that the server is known before the upload.
        it.pass(0).await;
        server.lose_the_next_answer();
        keep(&it.store, &draft).await;
        it.drain(0).await;
        assert_eq!(server.drafts().len(), 1, "{kind:?} {renames}");

        // Long past the retry's wait.
        it.pass(86_400).await;
        it.pass(172_800).await;
        assert_eq!(server.drafts().len(), 1, "{kind:?} {renames}");
        assert_eq!(server.uploads(), 1, "{kind:?} {renames}");
        assert_eq!(it.words().await, ["to be continued"], "{kind:?} {renames}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_being_sent_is_not_taken_for_a_draft() {
    for kind in EVERY {
        let server = Server::start(kind).await;
        server.hold_a_message_being_sent();
        let mut it = server.device().await;
        it.pass(0).await;
        assert!(it.words().await.is_empty(), "{kind:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_written_again_since_is_not_removed() {
    for kind in EVERY {
        let (server, mut ada, mut bea) = passed_on(kind).await;
        bea.write("to be continued", "what bea wrote").await;
        bea.pass(1).await;
        // Ada discards without having looked.
        ada.discard("to be continued").await;
        ada.drain(2).await;
        assert_eq!(server.drafts(), ["what bea wrote"], "{kind:?}");
        ada.pass(3).await;
        assert_eq!(ada.words().await, ["what bea wrote"], "{kind:?}");
        assert_eq!(server.drafts(), ["what bea wrote"], "{kind:?}");
    }
}

/// Outlook changes a draft where it is: the same id, another `changeKey`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_changed_in_place_is_not_removed_by_its_old_version() {
    let (server, mut ada, _) = passed_on(Kind::Graph).await;
    let Server::Graph(mailbox, _) = &server else {
        unreachable!("a Graph server was asked for");
    };
    {
        let mut mailbox = mailbox.lock().unwrap();
        let message = mailbox.held.iter_mut().find(|m| m.drafts).unwrap();
        message.raw = String::from_utf8(message.raw.clone())
            .unwrap()
            .replace("to be continued", "changed in place")
            .into_bytes();
        message.change += 1;
    }
    ada.discard("to be continued").await;
    ada.drain(1).await;
    assert_eq!(server.drafts(), ["changed in place"]);
    ada.pass(2).await;
    assert_eq!(ada.words().await, ["changed in place"]);
    assert_eq!(server.drafts(), ["changed in place"]);
}
