//! An assistant's side of the pipe: what it is told, what it may reach, and what it leaves behind.

use crate::{Host, serve};
use mail_core::fixtures::seed;
use mail_core::{Mail, Store};
use mail_domain::{
    AccountId, Attachment, Body, DraftId, Fetched, Ingest, Inline, IsDefault, MailboxRef, Message,
    MessageKey, MoveExt, PartContent, ProtoOp, RemoteRef, RfcMessageId, SpecialUse, UidValidity,
};
use mail_logic::compose::Writing;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::io::{
    AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, ReadHalf, WriteHalf,
};

const OPEN: &str = "me@example.test";
const CLOSED: &str = "secret@example.test";

/// The person: which accounts they allow, which can change, and the drafts put before them.
#[derive(Debug, Default, Clone)]
struct Person {
    allowed: Arc<Mutex<Vec<String>>>,
    shown: Arc<Mutex<Vec<DraftId>>>,
}

impl Host for Person {
    fn allowed(&self, mut addresses: Vec<String>) -> Vec<String> {
        let allowed = self.allowed.lock().unwrap();
        addresses.retain(|address| allowed.contains(address));
        addresses
    }

    fn writing(&self) -> Writing {
        Writing::PLAIN
    }

    async fn open(&self, draft: DraftId) -> Result<(), String> {
        self.shown.lock().unwrap().push(draft);
        Ok(())
    }
}

/// An assistant connected to a person's mail: one account they allow and one they do not.
struct Assistant {
    store: Arc<Store>,
    person: Person,
    to: WriteHalf<DuplexStream>,
    from: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    asked: u32,
    _dir: tempfile::TempDir,
}

impl Assistant {
    async fn connect() -> Assistant {
        let (dir, store) = seed::open().await;
        for (n, address) in [(1, OPEN), (2, CLOSED)] {
            let account = account(n);
            seed::add(&store, &account, address).await;
            seed::add_identity(&store, &account, address, IsDefault::Default).await;
            // The folder a server marks for drafts is the one a draft is copied to.
            let folders = [
                seed::folder(&account, "INBOX", None),
                seed::folder(&account, "Drafts", Some(SpecialUse::Drafts)),
            ];
            seed::put_folders(&store, &account, &folders).await;
            let mut caps = seed::caps();
            caps.move_ext = MoveExt::Supported;
            seed::set_caps(&store, &account, &caps).await;
        }
        letter(&store, 1, "Spring figures", "The total is 40.").await;
        letter(&store, 2, "Private figures", "The pin is 1234.").await;
        let store = Arc::new(store);
        let person = Person::default();
        person.allowed.lock().unwrap().push(OPEN.to_owned());
        let mail = Mail::new(store.clone(), tokio::runtime::Handle::current());
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (input, output) = tokio::io::split(theirs);
        tokio::spawn(serve(mail, person.clone(), input, output));
        let (from, to) = tokio::io::split(ours);
        let mut assistant = Assistant {
            store,
            person,
            to,
            from: BufReader::new(from).lines(),
            asked: 0,
            _dir: dir,
        };
        let hello = assistant
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1" }
                }),
            )
            .await;
        assert_eq!(hello["serverInfo"]["name"], "mailo");
        assistant
            .send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        assistant
    }

    async fn send(&mut self, message: Value) {
        self.to
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.asked += 1;
        let id = self.asked;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        let line = self.from.next_line().await.unwrap().expect("an answer");
        let mut answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["id"], id, "{answer}");
        answer["result"].take()
    }

    /// What `tool` answers.
    async fn does(&mut self, tool: &str, asked: Value) -> Value {
        let mut result = self
            .request("tools/call", json!({ "name": tool, "arguments": asked }))
            .await;
        assert_ne!(result["isError"], true, "{tool}: {result}");
        result["structuredContent"].take()
    }

    /// Why `tool` would not.
    async fn refused(&mut self, tool: &str, asked: Value) -> String {
        let result = self
            .request("tools/call", json!({ "name": tool, "arguments": asked }))
            .await;
        assert_eq!(result["isError"], true, "{tool}: {result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }

    /// The one conversation in the open account, and its message.
    async fn figures(&mut self) -> (Value, Value) {
        let found = self
            .does("search_mail", json!({ "search": "figures" }))
            .await;
        let thread = found["conversations"][0]["conversation"].clone();
        let read = self
            .does("read_conversation", json!({ "conversation": thread }))
            .await;
        let message = read["messages"][0]["message"].clone();
        (thread, message)
    }
}

fn account(n: u128) -> AccountId {
    mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(n))
}

/// A message from Ada in account `n`'s inbox, with a file of the same words.
async fn letter(store: &Store, n: u128, subject: &str, text: &str) {
    let raw = seed::put_blob(store, subject.as_bytes()).await;
    let file = seed::put_blob(store, text.as_bytes()).await;
    let body = Body::Present {
        text: Some(text.to_owned()),
        raw,
    };
    let files = vec![Attachment {
        name: "figures.txt".to_owned(),
        mime: "text/plain".parse().unwrap(),
        size: text.len() as u64,
        content: PartContent::Held(file),
        inline: Inline::Attached,
    }];
    let uid = u32::try_from(n).unwrap();
    keep(store, n, uid, from_ada(uid, subject, body, files)).await;
}

/// Message `uid` from Ada, holding `body` and `files`.
fn from_ada(uid: u32, subject: &str, body: Body, files: Vec<Attachment>) -> Message {
    let mut message =
        mail_domain::testing::message(u128::from(uid), "ada@example.test", subject, "");
    message.body = body;
    message.attachments = files;
    message
}

/// `message`, kept as the `uid`th of account `n`'s inbox.
async fn keep(store: &Store, n: u128, uid: u32, mut message: Message) {
    let account = account(n);
    let raw = message.body.raw().unwrap();
    let id = RfcMessageId::parse(&format!("letter{uid}@example.test")).unwrap();
    message.account = account.clone();
    message.key = MessageKey::Rfc(id.clone());
    message.rfc_message_id = Some(id);
    let ingest = Ingest {
        mailbox: MailboxRef {
            account: account.clone(),
            path: "INBOX".to_owned(),
        },
        validity: UidValidity::Same,
        cursor: None,
        messages: vec![Fetched {
            remote: RemoteRef::Imap {
                mailbox: "INBOX".to_owned(),
                uidvalidity: 7,
                uid,
            },
            key: message.key.clone(),
            raw,
            message,
        }],
        flags: vec![],
        flag_colors: Vec::new(),
        reply_marks: Vec::new(),
        labels: vec![],
        label_names: Vec::new(),
        provider_threads: Vec::new(),
        gone: vec![],
    };
    mail_core::write::ingest(store, &account, ingest, &[], jiff::Timestamp::now())
        .await
        .unwrap();
}

/// No tool sends, files or deletes, and what a tool does is said in its hints.
#[tokio::test]
async fn the_tools_read_and_draft_and_no_more() {
    let mut assistant = Assistant::connect().await;
    let listed = assistant.request("tools/list", json!({})).await;
    assert!(!listed.to_string().contains("\"format\""), "{listed}");
    let tools: Vec<(&str, bool)> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| {
            let reads = tool["annotations"]["readOnlyHint"].as_bool().unwrap();
            (tool["name"].as_str().unwrap(), reads)
        })
        .collect();
    let mut tools = tools;
    tools.sort_unstable();
    assert_eq!(
        tools,
        [
            ("create_draft", false),
            ("draft_reply", false),
            ("list_accounts", true),
            ("open_draft", false),
            ("read_attachment", true),
            ("read_conversation", true),
            ("search_mail", true),
        ]
    );
}

#[tokio::test]
async fn an_account_allowed_is_searched_and_read_and_left_unread() {
    let mut assistant = Assistant::connect().await;
    let accounts = assistant.does("list_accounts", json!({})).await;
    assert_eq!(accounts["accounts"], json!([OPEN]));
    // The inbox, and a search every account's mail matches.
    for search in [
        "",
        "figures",
        "from:ada",
        "account:secret@example.test OR figures",
    ] {
        let found = assistant
            .does("search_mail", json!({ "search": search }))
            .await;
        let rows = found["conversations"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{search:?}: {found}");
        assert_eq!(rows[0]["subject"], "Spring figures");
        assert_eq!(rows[0]["unread"], true);
    }
    let (thread, message) = assistant.figures().await;
    let read = assistant
        .does("read_conversation", json!({ "conversation": thread }))
        .await;
    assert_eq!(read["messages"][0]["text"], "The total is 40.");
    assert_eq!(read["messages"][0]["attachments"][0]["name"], "figures.txt");
    let file = assistant
        .does("read_attachment", json!({ "message": message, "index": 0 }))
        .await;
    assert_eq!(file["text"].as_str().unwrap().trim(), "The total is 40.");
    let found = assistant
        .does("search_mail", json!({ "search": "is:unread" }))
        .await;
    assert_eq!(
        found["conversations"].as_array().unwrap().len(),
        1,
        "{found}"
    );
}

/// Mail of an account not allowed is not there, by any tool that takes an id.
#[tokio::test]
async fn an_account_not_allowed_cannot_be_reached_by_its_ids() {
    let mut assistant = Assistant::connect().await;
    // The ids as another program could have learnt them, while the account was open.
    *assistant.person.allowed.lock().unwrap() = vec![CLOSED.to_owned()];
    let (thread, message) = assistant.figures().await;
    let draft = assistant
        .does("create_draft", json!({ "subject": "s", "text": "t" }))
        .await["draft"]
        .clone();
    *assistant.person.allowed.lock().unwrap() = vec![OPEN.to_owned()];
    for (tool, asked) in [
        ("read_conversation", json!({ "conversation": thread })),
        ("read_attachment", json!({ "message": message, "index": 0 })),
        (
            "draft_reply",
            json!({ "message": message, "text": "hello" }),
        ),
        ("open_draft", json!({ "draft": draft })),
    ] {
        let why = assistant.refused(tool, asked).await;
        assert!(why.starts_with("there is no such"), "{tool}: {why}");
    }
    let why = assistant
        .refused(
            "create_draft",
            json!({ "from": CLOSED, "subject": "s", "text": "t" }),
        )
        .await;
    assert!(why.contains("not an account open to assistants"), "{why}");
    assert!(assistant.person.shown.lock().unwrap().is_empty());
}

/// Mail that came as a web page is read as its words, without what only a program would see.
#[tokio::test]
async fn a_message_of_html_alone_is_read_without_its_hidden_characters() {
    let mut assistant = Assistant::connect().await;
    let raw = "Content-Type: text/html; charset=utf-8\r\n\r\n\
        <p>Your code is <b>48\u{202e}21\u{e0041}</b> \u{1f469}\u{200d}\u{1f4bb}</p>\r\n";
    let raw = seed::put_blob(&assistant.store, raw.as_bytes()).await;
    let body = Body::Present { text: None, raw };
    let message = from_ada(3, "Sign in", body, vec![]);
    keep(&assistant.store, 1, 3, message).await;
    let found = assistant
        .does("search_mail", json!({ "search": "subject:sign" }))
        .await;
    let thread = &found["conversations"][0]["conversation"];
    let read = assistant
        .does("read_conversation", json!({ "conversation": thread }))
        .await;
    let text = read["messages"][0]["text"].as_str().unwrap();
    // Nor in what a reply quotes of it.
    let message = &read["messages"][0]["message"];
    let reply = assistant
        .does(
            "draft_reply",
            json!({ "message": message, "text": "Thanks" }),
        )
        .await;
    let quoted = reply["text"].as_str().unwrap();
    assert!(quoted.contains("Your code is 4821"), "{quoted:?}");
    assert!(
        text.contains("Your code is 4821 \u{1f469}\u{200d}\u{1f4bb}"),
        "{text:?}"
    );
}

/// A long conversation comes its newest part first, each part in the order it was written.
#[tokio::test]
async fn a_long_conversation_is_read_a_part_at_a_time() {
    let mut assistant = Assistant::connect().await;
    let thread = mail_domain::testing::message(10, "ada@example.test", "", "").thread;
    for uid in 10_u32..32 {
        let raw = seed::put_blob(&assistant.store, &uid.to_le_bytes()).await;
        let text = Some(format!("number {uid}"));
        let mut message = from_ada(uid, "Plans", Body::Present { text, raw }, vec![]);
        message.thread = thread;
        keep(&assistant.store, 1, uid, message).await;
    }
    for (skip, numbers, earlier) in [(0, 12..32, 2), (20, 10..12, 0), (99, 0..0, 0)] {
        let asked = json!({ "conversation": thread.to_string(), "skip": skip });
        let read = assistant.does("read_conversation", asked).await;
        let texts: Vec<&str> = read["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["text"].as_str().unwrap())
            .collect();
        let expected: Vec<String> = numbers.map(|uid| format!("number {uid}")).collect();
        assert_eq!(texts, expected, "skipping {skip}");
        assert_eq!(read["earlier"], earlier, "skipping {skip}");
    }
}

/// Switching the last account off counts from the next call, on a connection already open.
#[tokio::test]
async fn an_account_switched_off_is_closed_at_once() {
    let mut assistant = Assistant::connect().await;
    assistant.figures().await;
    assistant.person.allowed.lock().unwrap().clear();
    let why = assistant.refused("search_mail", json!({})).await;
    assert!(why.contains("Settings"), "{why}");
}

/// A draft is kept from the account allowed, shown to the person when asked, and queues nothing.
#[tokio::test]
async fn drafts_are_kept_and_shown_and_never_sent() {
    let mut assistant = Assistant::connect().await;
    let made = assistant
        .does(
            "create_draft",
            json!({ "to": ["Ada <ada@example.test>"], "subject": "Lunch", "text": "At noon?" }),
        )
        .await;
    assert_eq!(made["from"], OPEN);
    assert!(
        made["text"].as_str().unwrap().starts_with("At noon?"),
        "{made}"
    );
    let (_, message) = assistant.figures().await;
    let reply = assistant
        .does(
            "draft_reply",
            json!({ "message": message, "text": "Thank you." }),
        )
        .await;
    assert_eq!(reply["to"], json!(["ada@example.test"]));
    let shown = assistant
        .does("open_draft", json!({ "draft": reply["draft"] }))
        .await;
    assert_eq!(shown["opened"], true);
    let asked: Vec<String> = assistant
        .person
        .shown
        .lock()
        .unwrap()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(json!(asked), json!([reply["draft"]]));
    let mut read = assistant.store.read().await.unwrap();
    let kept = mail_core::read::drafts(&mut read, &account(1))
        .await
        .unwrap();
    assert_eq!(kept.len(), 2);
    drop(read);
    // Each goes to the server's Drafts, as any draft does, and nothing else is asked of it.
    let asked = seed::outbox_ops(&assistant.store, &account(1)).await;
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(
        asked
            .iter()
            .all(|op| matches!(op, ProtoOp::KeepDraft { .. })),
        "{asked:?}"
    );
}

/// What is no address is refused, and nothing is kept.
#[tokio::test]
async fn a_draft_to_nobody_real_is_not_kept() {
    let mut assistant = Assistant::connect().await;
    let why = assistant
        .refused(
            "create_draft",
            json!({ "to": ["not an address"], "subject": "s", "text": "t" }),
        )
        .await;
    assert!(why.contains("is not an address"), "{why}");
    let mut read = assistant.store.read().await.unwrap();
    let kept = mail_core::read::drafts(&mut read, &account(1))
        .await
        .unwrap();
    assert!(kept.is_empty());
}
