//! An assistant's side of the pipe: what it is told, what it may reach, and what it leaves behind.

use crate::{Host, serve};
use mail_core::fixtures::seed;
use mail_core::{Mail, Store};
use mail_domain::{
    AccountId, Attachment, Body, Fetched, Ingest, Inline, IsDefault, MailboxRef, MailboxRole,
    Message, MessageId, MessageKey, MoveExt, On, Op, PartContent, ProtoOp, RemoteRef, RfcMessageId,
    SpecialUse, ThreadId, UidValidity,
};
use mail_logic::compose::Writing;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{
    AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, ReadHalf, WriteHalf,
};

const ME: &str = "me@example.test";
const WORK: &str = "work@example.test";

/// The person, who signs nothing.
struct Person;

impl Host for Person {
    fn writing(&self) -> Writing {
        Writing::PLAIN
    }
}

/// An assistant connected to a person's two accounts.
struct Assistant {
    store: Arc<Store>,
    to: WriteHalf<DuplexStream>,
    from: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    asked: u32,
    _dir: tempfile::TempDir,
}

impl Assistant {
    async fn connect() -> Assistant {
        let (dir, store) = seed::open().await;
        for (n, address) in [(1, ME), (2, WORK)] {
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
        letter(&store, 2, "Winter plans", "We ski.").await;
        let store = Arc::new(store);
        let mail = Mail::new(store.clone(), tokio::runtime::Handle::current());
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (input, output) = tokio::io::split(theirs);
        tokio::spawn(serve(mail, Person, input, output));
        let (from, to) = tokio::io::split(ours);
        let mut assistant = Assistant {
            store,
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

    /// The conversation in the first account, and its message.
    async fn figures(&mut self) -> (Value, Value) {
        let found = self
            .does("search_mail", json!({ "search": "spring" }))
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

/// No tool sends or deletes, and what a tool does is said in its hints.
#[tokio::test]
async fn the_tools_read_sort_and_draft_and_no_more() {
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
            ("read_attachment", true),
            ("read_conversation", true),
            ("search_mail", true),
            ("snooze_mail", false),
            ("sort_mail", false),
        ]
    );
}

#[tokio::test]
async fn every_account_is_searched_and_read_and_left_unread() {
    let mut assistant = Assistant::connect().await;
    let accounts = assistant.does("list_accounts", json!({})).await;
    assert_eq!(accounts["accounts"], json!([ME, WORK]));
    for (search, accounts) in [
        ("", vec![ME, WORK]),
        ("from:ada", vec![ME, WORK]),
        ("spring", vec![ME]),
        ("account:work@example.test", vec![WORK]),
    ] {
        let found = assistant
            .does("search_mail", json!({ "search": search }))
            .await;
        let rows = found["conversations"].as_array().unwrap();
        let mut from: Vec<&str> = rows
            .iter()
            .map(|row| row["account"].as_str().unwrap())
            .collect();
        from.sort_unstable();
        assert_eq!(from, accounts, "{search:?}: {found}");
        assert!(rows.iter().all(|row| row["unread"] == true), "{found}");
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
        2,
        "{found}"
    );
}

/// Mail that came as a web page is read as its words, without what only a program would see.
#[tokio::test]
async fn a_message_of_html_alone_is_read_without_its_hidden_characters() {
    let mut assistant = Assistant::connect().await;
    let raw = "Content-Type: text/html; charset=utf-8\r\n\r\n\
        <p>Your code is <b>48\u{202e}21\u{e0041}</b> \u{1f469}\u{200d}\u{1f4bb}</p>\r\n";
    let text = mail_domain::mime::parse(raw.as_bytes()).unwrap().words();
    let raw = seed::put_blob(&assistant.store, raw.as_bytes()).await;
    let body = Body::Present { text, raw };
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

/// A draft is kept in the account named, waits in Drafts, and queues nothing.
#[tokio::test]
async fn drafts_are_kept_and_never_sent() {
    let mut assistant = Assistant::connect().await;
    let made = assistant
        .does(
            "create_draft",
            json!({ "from": ME, "to": ["Ada <ada@example.test>"], "subject": "Lunch", "text": "At noon?" }),
        )
        .await;
    assert_eq!(made["from"], ME);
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

/// With several accounts and none chosen, or one mailo does not have, the assistant is told which
/// there are.
#[tokio::test]
async fn a_draft_from_no_account_in_particular_is_asked_about() {
    let mut assistant = Assistant::connect().await;
    for (from, said) in [
        (Value::Null, "which account"),
        (json!("other@example.test"), "is not an account in mailo"),
    ] {
        let asked = json!({ "from": from, "subject": "s", "text": "t" });
        let why = assistant.refused("create_draft", asked).await;
        assert!(why.contains(said), "{why}");
    }
}

/// What is no address is refused, and nothing is kept.
#[tokio::test]
async fn a_draft_to_nobody_real_is_not_kept() {
    let mut assistant = Assistant::connect().await;
    let why = assistant
        .refused(
            "create_draft",
            json!({ "from": ME, "to": ["not an address"], "subject": "s", "text": "t" }),
        )
        .await;
    assert!(why.contains("is not an address"), "{why}");
    let mut read = assistant.store.read().await.unwrap();
    let kept = mail_core::read::drafts(&mut read, &account(1))
        .await
        .unwrap();
    assert!(kept.is_empty());
}

/// Each way of sorting is done here, asked of the server when it has a say, and taken back by its
/// opposite.
#[tokio::test]
async fn mail_is_sorted_and_put_back() {
    let mut assistant = Assistant::connect().await;
    let (thread, _) = assistant.figures().await;
    for (action, search, found, told) in [
        ("mark_read", "is:unread spring", 0, 1),
        ("mark_unread", "is:unread spring", 1, 2),
        ("star", "is:starred spring", 1, 3),
        ("unstar", "is:starred spring", 0, 4),
        ("archive", "in:inbox spring", 0, 5),
        ("move_to_inbox", "in:inbox spring", 1, 6),
    ] {
        let asked = json!({ "conversations": [thread], "action": action });
        for note in [Value::Null, json!("it was so already")] {
            let sorted = assistant.does("sort_mail", asked.clone()).await;
            let became = &sorted["conversations"][0];
            assert_eq!(became["done"], true, "{action}: {sorted}");
            assert_eq!(became["note"], note, "{action}");
        }
        let listed = assistant
            .does("search_mail", json!({ "search": search }))
            .await;
        let rows = listed["conversations"].as_array().unwrap().len();
        assert_eq!(rows, found, "{action}: {listed}");
        let queued = seed::outbox_ops(&assistant.store, &account(1)).await;
        assert!(queued.len() <= told, "{action}: {queued:?}");
    }
}

/// A snoozed conversation leaves the inbox until its time, or until it is brought back; a time that
/// has passed, or is none, puts nothing off.
#[tokio::test]
async fn mail_is_snoozed_and_brought_back() {
    let mut assistant = Assistant::connect().await;
    let (thread, _) = assistant.figures().await;
    for until in ["2001-01-01", "when pigs fly"] {
        let asked = json!({ "conversations": [thread], "until": until });
        assistant.refused("snooze_mail", asked).await;
    }
    let inbox = |listed: &Value| {
        let rows = listed["conversations"].as_array().unwrap().clone();
        rows.into_iter().find(|row| row["conversation"] == thread)
    };
    let asked = json!({ "conversations": [thread], "until": "+3d" });
    let snoozed = assistant.does("snooze_mail", asked).await;
    assert_eq!(snoozed["conversations"][0]["done"], true, "{snoozed}");
    assert!(snoozed["until"].is_string(), "{snoozed}");
    let listed = assistant.does("search_mail", json!({})).await;
    assert_eq!(inbox(&listed), None);
    let all = assistant
        .does("search_mail", json!({ "search": "spring" }))
        .await;
    assert!(all["conversations"][0]["snoozed"].is_string(), "{all}");

    let asked = json!({ "conversations": [thread], "action": "move_to_inbox" });
    assistant.does("sort_mail", asked).await;
    let listed = assistant.does("search_mail", json!({})).await;
    let back = inbox(&listed).expect("back in the inbox");
    assert_eq!(back["snoozed"], Value::Null);
}

/// Of a conversation in several places only what is in the inbox is archived, and only that and
/// what was archived comes back: a reply stays in Sent, and what was put in Spam or Trash there.
/// Snoozed, it can still be brought back.
#[tokio::test]
async fn a_conversation_in_several_places_keeps_the_rest_where_it_is() {
    use MailboxRole::{Archive, Inbox, Sent, Spam, Trash};
    for other in [Sent, Spam, Trash] {
        let mut assistant = Assistant::connect().await;
        let (thread, _) = assistant.figures().await;
        let id = ThreadId::from_uuid(thread.as_str().unwrap().parse().unwrap());
        let raw = seed::put_blob(&assistant.store, b"second").await;
        let text = Some("Thanks.".to_owned());
        let mut second = from_ada(
            21,
            "Re: Spring figures",
            Body::Present { text, raw },
            vec![],
        );
        second.thread = id;
        second.mailbox = other;
        keep(&assistant.store, 1, 21, second).await;
        let held = {
            let mut read = assistant.store.read().await.unwrap();
            let held = mail_core::read::thread(&mut read, id).await.unwrap();
            held.unwrap().messages
        };
        let mut was = [Inbox, other];
        was.sort_unstable();
        assert_eq!(places(&assistant.store, &held).await, was);

        let all = json!([thread]);
        let snooze = json!({ "conversations": all, "until": "+3d" });
        let slept = assistant.does("snooze_mail", snooze.clone()).await;
        assert_eq!(slept["conversations"][0]["done"], true, "{slept}");
        for (action, first) in [("move_to_inbox", Inbox), ("archive", Archive)] {
            let asked = json!({ "conversations": all, "action": action });
            let sorted = assistant.does("sort_mail", asked).await;
            assert_eq!(
                sorted["conversations"][0]["done"], true,
                "{action}: {sorted}"
            );
            let mut now = [first, other];
            now.sort_unstable();
            assert_eq!(places(&assistant.store, &held).await, now, "{action}");
        }
        let asleep = assistant.does("snooze_mail", snooze).await;
        assert_eq!(asleep["conversations"][0]["done"], false, "{asleep}");
        let asked = json!({ "conversations": all, "action": "move_to_inbox" });
        let back = assistant.does("sort_mail", asked).await;
        assert_eq!(back["conversations"][0]["done"], true, "{back}");
        assert_eq!(places(&assistant.store, &held).await, was, "{other:?}");
    }
}

/// Where `messages` are, sorted.
async fn places(store: &Store, messages: &[MessageId]) -> Vec<MailboxRole> {
    let mut read = store.read().await.unwrap();
    let mut places = Vec::new();
    for &id in messages {
        let message = mail_core::read::message(&mut read, id).await.unwrap();
        places.push(message.unwrap().mailbox);
    }
    places.sort_unstable();
    places
}

/// What is in Spam or Trash stays there, whatever a message talks the assistant into, and one
/// conversation that cannot be sorted keeps no other from it.
#[tokio::test]
async fn what_was_put_aside_stays_and_the_rest_is_sorted() {
    let mut assistant = Assistant::connect().await;
    let (thread, _) = assistant.figures().await;
    let held = ThreadId::from_uuid(thread.as_str().unwrap().parse().unwrap());
    let now = jiff::Timestamp::now();
    for (op, place) in [(Op::Spam, "in:spam spring"), (Op::Trash, "in:trash spring")] {
        let mut write = assistant.store.write().await.unwrap();
        mail_core::act::perform_in(&mut write, On::Conversation(held), op, now)
            .await
            .unwrap();
        write.commit().await.unwrap();
        let asked = json!({ "conversations": [thread], "action": "move_to_inbox" });
        let sorted = assistant.does("sort_mail", asked).await;
        let became = &sorted["conversations"][0];
        assert_eq!(became["done"], false, "{place}: {sorted}");
        assert!(became["note"].as_str().unwrap().contains("Spam or Trash"));
        let listed = assistant
            .does("search_mail", json!({ "search": place }))
            .await;
        assert_eq!(
            listed["conversations"][0]["conversation"], thread,
            "{place}"
        );
    }

    let winter = assistant
        .does("search_mail", json!({ "search": "winter" }))
        .await;
    let winter = winter["conversations"][0]["conversation"].clone();
    let asked = json!({
        "conversations": ["nothing", uuid::Uuid::nil(), winter],
        "action": "archive",
    });
    let sorted = assistant.does("sort_mail", asked).await;
    let done: Vec<&Value> = sorted["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|became| &became["done"])
        .collect();
    assert_eq!(done, [false, false, true], "{sorted}");

    let many = vec![winter; 51];
    let asked = json!({ "conversations": many, "action": "star" });
    let why = assistant.refused("sort_mail", asked).await;
    assert!(why.contains("at most 50"), "{why}");
}
