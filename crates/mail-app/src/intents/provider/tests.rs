//! The provider over a store, with no bus: what an action does, what it hands back to undo it,
//! and what it labels as somebody else's words.

use super::*;
use crate::intents::wire::{Integrity, Invocation, Label, Output, Target};
use jiff::Timestamp;
use mail_core::Store;
use mail_core::fixtures::seed;
use mail_domain::AccountId;
use mail_domain::id::{account_id_from_uuid, new_account_id};
use mail_domain::*;
use mail_ui_model::ask;

fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
}

fn thread_of(n: u128) -> ThreadId {
    ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n))
}

fn message(n: u128, subject: &str, body: &str) -> Message {
    Message {
        id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n)),
        thread: thread_of(n),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&format!("m{n}@b.c")).unwrap()),
        date: jiff::Timestamp::from_second(1_700_000_000 + n as i64 * 60).expect("time"),
        from: Some(Address {
            name: Some("Ada".to_owned()),
            email: "ada@b.c".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: subject.to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&format!("m{n}@b.c")),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some(body.to_owned()),
            raw: BlobHash::of(body.as_bytes()),
        },
        attachments: vec![],
    }
}

fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::Supported,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Idle,
        archive: ArchiveMeans::DropInbox,
        folders: FolderRoles::default(),
        condstore: Condstore::Supported,
        move_ext: MoveExt::Supported,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Yes,
        connections: ConnectionBudget::default(),
        observed_at: Timestamp::now(),
    }
}

/// A store with one account that can send, and three conversations in its inbox.
pub(crate) async fn world() -> (Provider, Arc<Store>, tempfile::TempDir) {
    world_opening(Opener::new(|_, _| Ok(()))).await
}

/// The same, opening conversations with `opener`.
async fn world_opening(opener: Opener) -> (Provider, Arc<Store>, tempfile::TempDir) {
    let (dir, store) = seed::open().await;
    let manual = presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.nowhere.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let preset = presets::manual("me@example.test", &manual, Timestamp::now());
    seed::add_planned(&store, &acct_account(), &preset.plan, None).await;
    seed::folders(&store, &acct_account(), &["INBOX"]).await;
    seed::add_identity(
        &store,
        &acct_account(),
        "me@example.test",
        IsDefault::Default,
    )
    .await;
    seed::set_caps(&store, &acct_account(), &caps()).await;
    for (n, subject, body) in [
        (1, "Lunch on Friday", "Shall we eat at noon?"),
        (2, "Quarterly report", "The numbers are attached."),
        (3, "Lunch menu", "Soup and bread."),
    ] {
        let message = message(n, subject, body);
        let held = message.id;
        let mut write = store.write().await.expect("a write");
        if let Body::Present { raw, .. } = &message.body {
            seed::blob(&mut write, *raw).await;
        }
        mail_core::write::apply(
            &mut write,
            &acct_account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::MessageUpsert(Box::new(message))],
            },
            jiff::Timestamp::now(),
        )
        .await
        .expect("apply");
        write.commit().await.expect("commit");
        // Where the server keeps it, so that what is done here has a server half to queue.
        seed::remote_at(
            &store,
            &acct_account(),
            &RemoteRef::Imap {
                mailbox: "INBOX".to_owned(),
                uidvalidity: 1,
                uid: n as u32,
            },
            held,
        )
        .await;
    }
    let store = Arc::new(store);
    let provider = Provider::new(store.clone(), mail_core::Vault::in_memory(), opener);
    (provider, store, dir)
}

fn id(kind: &str, key: impl std::fmt::Display) -> EntityId {
    EntityId {
        app: DESKTOP_ID.to_owned(),
        kind: kind.to_owned(),
        key: key.to_string(),
    }
}

fn threads(ns: &[u128]) -> Target {
    Target::Entities(
        ns.iter()
            .map(|n| id("mail.thread", thread_of(*n).as_uuid()))
            .collect(),
    )
}

/// The router's label for what the person typed.
fn typed() -> serde_json::Value {
    serde_json::json!({ "integrity": "trusted", "confidentiality": { "kind": "public" },
                        "classes": [], "sources": [{ "kind": "user" }] })
}

/// The router's label for what an agent took from a message.
fn lifted() -> serde_json::Value {
    serde_json::json!({ "integrity": "untrusted", "confidentiality": { "kind": "private", "v": ["work"] },
                        "classes": ["mail"], "sources": [{ "kind": "mail" }, { "kind": "model", "v": "planner" }] })
}

/// An invocation as the router sends it: `args` are `(name, value as JSON)`, each typed by the
/// person.
fn call(action: &str, target: Target, args: &[(&str, serde_json::Value)]) -> Invocation {
    let labelled: Vec<_> = args
        .iter()
        .map(|(name, value)| (*name, value.clone(), typed()))
        .collect();
    call_labelled(action, target, &labelled)
}

/// The same, each argument with the label given.
fn call_labelled(
    action: &str,
    target: Target,
    args: &[(&str, serde_json::Value, serde_json::Value)],
) -> Invocation {
    let args: serde_json::Map<String, serde_json::Value> = args
        .iter()
        .map(|(name, value, label)| {
            (
                (*name).to_owned(),
                serde_json::json!({ "value": value, "label": label }),
            )
        })
        .collect();
    let target = match target {
        Target::Entities(ids) => {
            serde_json::json!({ "kind": "entities", "v": ids.iter().map(|i| serde_json::json!({"app": i.app, "kind": i.kind, "key": i.key})).collect::<Vec<_>>() })
        }
        _ => serde_json::json!({ "kind": "nothing" }),
    };
    serde_json::from_value(serde_json::json!({
        "call": 1, "action": action, "target": target, "args": args, "space": "work",
    }))
    .expect("an invocation")
}

fn text(value: &str) -> serde_json::Value {
    serde_json::json!({ "kind": "text", "v": value })
}

fn token_of(outcome: &Outcome) -> String {
    match &outcome.undo {
        Undoable::Yes(token) => token.clone(),
        Undoable::No => panic!("no undo token: {outcome:?}"),
    }
}

async fn summary(store: &Store, n: u128) -> ThreadSummary {
    let mut read = store.read().await.expect("a read");
    mail_core::read::thread(&mut read, thread_of(n))
        .await
        .expect("thread")
        .expect("a thread")
        .summary
}

/// The draft `id`, or nothing when there is none.
async fn draft_of(store: &Store, id: DraftId) -> Option<Draft> {
    let mut read = store.read().await.expect("a read");
    mail_core::read::draft(&mut read, id)
        .await
        .expect("a draft")
}

#[tokio::test]
async fn archiving_takes_the_conversation_out_of_the_inbox_and_the_token_puts_it_back() {
    let (provider, store, _dir) = world().await;
    let outcome = provider
        .perform(&call("mail.thread.archive", threads(&[1]), &[]))
        .await
        .expect("archived");
    assert_eq!(outcome.said.as_deref(), Some("Archived"));
    assert!(
        !summary(&store, 1)
            .await
            .mailboxes
            .contains(MailboxRole::Inbox),
        "still in the inbox"
    );
    assert!(
        summary(&store, 2)
            .await
            .mailboxes
            .contains(MailboxRole::Inbox),
        "only the named one moves"
    );
    // The server is told too, as a click tells it.
    let queued = seed::outbox_ops(&store, &acct_account()).await;
    assert!(
        queued
            .iter()
            .any(|op| matches!(op, ProtoOp::SetLabels { .. } | ProtoOp::SetMailbox { .. })),
        "nothing was queued for the server: {queued:?}"
    );

    let token = token_of(&outcome);
    assert_eq!(provider.undo(&token).await, Ok(()));
    assert!(
        summary(&store, 1)
            .await
            .mailboxes
            .contains(MailboxRole::Inbox),
        "not put back"
    );
    assert_eq!(
        provider.undo(&token).await,
        Err(UndoFault::Gone),
        "a token is used once"
    );
}

/// Make every write to the outbox fail, as a full disk or a locked database would.
async fn refuse_queueing(store: &Store) {
    seed::refuse_outbox_writes(store).await;
}

#[tokio::test]
async fn an_archive_the_server_cannot_be_told_is_not_done_here_either() {
    // Queued work that failed to be queued is in no outbox: nothing would retry it or say so,
    // and the next sync would put the conversation back in the inbox without a word.
    let (provider, store, _dir) = world().await;
    refuse_queueing(&store).await;
    assert!(
        provider
            .perform(&call("mail.thread.archive", threads(&[1]), &[]))
            .await
            .is_err(),
        "the archive said it was done"
    );
    assert!(
        summary(&store, 1)
            .await
            .mailboxes
            .contains(MailboxRole::Inbox),
        "archived here, while the server was never told"
    );
}

#[tokio::test]
async fn an_undo_the_server_cannot_be_told_is_not_done_here_either() {
    let (provider, store, _dir) = world().await;
    let outcome = provider
        .perform(&call("mail.thread.archive", threads(&[1]), &[]))
        .await
        .expect("archived");
    refuse_queueing(&store).await;
    assert_eq!(
        provider.undo(&token_of(&outcome)).await,
        Err(UndoFault::Conflict)
    );
    assert!(
        !summary(&store, 1)
            .await
            .mailboxes
            .contains(MailboxRole::Inbox),
        "put back here, while the server keeps it archived"
    );
}

#[tokio::test]
async fn one_gesture_on_several_conversations_is_one_undo() {
    let (provider, store, _dir) = world().await;
    let outcome = provider
        .perform(&call("mail.thread.star", threads(&[1, 3]), &[]))
        .await
        .expect("starred");
    assert_eq!(
        outcome.said.as_deref(),
        Some("Starred \u{b7} 2 conversations")
    );
    assert_eq!(summary(&store, 1).await.star, Star::Starred);
    assert_eq!(summary(&store, 3).await.star, Star::Starred);
    assert_eq!(summary(&store, 2).await.star, Star::Unstarred);
    assert_eq!(provider.undo(&token_of(&outcome)).await, Ok(()));
    assert_eq!(summary(&store, 1).await.star, Star::Unstarred);
    assert_eq!(summary(&store, 3).await.star, Star::Unstarred);
}

#[tokio::test]
async fn unstarring_is_the_other_way_and_is_undone_the_same() {
    let (provider, store, _dir) = world().await;
    provider
        .perform(&call("mail.thread.star", threads(&[2]), &[]))
        .await
        .expect("starred");
    let outcome = provider
        .perform(&call("mail.thread.unstar", threads(&[2]), &[]))
        .await
        .expect("unstarred");
    assert_eq!(summary(&store, 2).await.star, Star::Unstarred);
    assert_eq!(provider.undo(&token_of(&outcome)).await, Ok(()));
    assert_eq!(summary(&store, 2).await.star, Star::Starred);
}

#[tokio::test]
async fn a_conversation_that_is_gone_refuses_before_anything_changes() {
    let (provider, store, _dir) = world().await;
    let gone = Target::Entities(vec![
        id("mail.thread", thread_of(1).as_uuid()),
        id("mail.thread", uuid::Uuid::from_u128(0xdead)),
    ]);
    let refused = provider
        .perform(&call("mail.thread.archive", gone, &[]))
        .await;
    assert!(
        matches!(refused, Err(AppRefusal::NotFound(_))),
        "{refused:?}"
    );
    assert!(
        summary(&store, 1)
            .await
            .mailboxes
            .contains(MailboxRole::Inbox),
        "the first was changed"
    );

    let not_a_thread = Target::Entities(vec![id("mail.draft", uuid::Uuid::from_u128(1))]);
    let refused = provider
        .perform(&call("mail.thread.archive", not_a_thread, &[]))
        .await;
    assert!(
        matches!(refused, Err(AppRefusal::NotFound(_))),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_label_is_put_on_and_taken_off_by_name_and_only_when_it_exists() {
    let (provider, store, _dir) = world().await;
    let label = mail_domain::Label {
        id: LabelId::generate(),
        account: acct_account(),
        name: "Work".to_owned(),
        color: None,
        origin: LabelOrigin::User,
    };
    let mut write = store.write().await.expect("a write");
    mail_core::write::apply(
        &mut write,
        &acct_account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::LabelUpsert(label.clone())],
        },
        jiff::Timestamp::now(),
    )
    .await
    .expect("label");
    write.commit().await.expect("commit");
    let outcome = provider
        .perform(&call(
            "mail.thread.label",
            threads(&[2]),
            &[("label", text("work"))],
        ))
        .await
        .expect("labelled");
    assert!(summary(&store, 2).await.labels.contains(&label.id));
    assert_eq!(provider.undo(&token_of(&outcome)).await, Ok(()));
    assert!(!summary(&store, 2).await.labels.contains(&label.id));

    provider
        .perform(&call(
            "mail.thread.label",
            threads(&[2]),
            &[("label", text("Work"))],
        ))
        .await
        .expect("labelled again");
    provider
        .perform(&call(
            "mail.thread.unlabel",
            threads(&[2]),
            &[("label", text("Work"))],
        ))
        .await
        .expect("unlabelled");
    assert!(!summary(&store, 2).await.labels.contains(&label.id));

    let unknown = provider
        .perform(&call(
            "mail.thread.label",
            threads(&[2]),
            &[("label", text("Nope"))],
        ))
        .await;
    assert!(matches!(unknown, Err(AppRefusal::Failed(_))), "{unknown:?}");
    let missing = provider
        .perform(&call("mail.thread.label", threads(&[2]), &[]))
        .await;
    assert!(
        matches!(missing, Err(AppRefusal::NeedsParam { ref param, .. }) if param == "label"),
        "{missing:?}"
    );
}

#[tokio::test]
async fn snoozing_sets_the_time_and_undo_brings_the_conversation_back() {
    let (provider, store, _dir) = world().await;
    let until = Timestamp::now().as_second() + 3600;
    let outcome = provider
        .perform(&call(
            "mail.thread.snooze",
            threads(&[1]),
            &[(
                "until",
                serde_json::json!({ "kind": "date_time", "v": until }),
            )],
        ))
        .await
        .expect("snoozed");
    assert!(
        matches!(summary(&store, 1).await.snooze, Snooze::Until(at) if at.as_second() == until),
        "{:?}",
        summary(&store, 1).await.snooze
    );
    assert_eq!(provider.undo(&token_of(&outcome)).await, Ok(()));
    assert_eq!(summary(&store, 1).await.snooze, Snooze::Inactive);
}

#[tokio::test]
async fn a_search_finds_conversations_by_mailos_own_language() {
    let (provider, _store, _dir) = world().await;
    let hits = provider.search("lunch").await;
    let subjects: Vec<&str> = hits
        .iter()
        .map(|hit| hit.entity.title.value.as_str())
        .collect();
    assert_eq!(hits.len(), 2, "{subjects:?}");
    assert!(subjects.contains(&"Lunch on Friday") && subjects.contains(&"Lunch menu"));
    let hit = &hits[0].entity;
    assert_eq!(hit.id.kind, "mail.thread");
    assert!(hit.id.key.parse::<uuid::Uuid>().is_ok());
    // A subject is somebody else's words, and says so.
    let json = serde_json::to_value(&hit.title).expect("json");
    assert_eq!(json["label"]["integrity"], "untrusted");
    assert_eq!(json["label"]["sources"][0]["kind"], "mail");

    assert!(provider.search("zebra").await.is_empty());

    let found = provider
        .perform(&call(
            "mail.thread.search",
            Target::Nothing,
            &[("query", text("report"))],
        ))
        .await
        .expect("searched");
    assert_eq!(found.said.as_deref(), Some("Found 1 conversation"));
    match found.value.expect("a value").value {
        Output::Entities(ids) => assert_eq!(ids, vec![id("mail.thread", thread_of(2).as_uuid())]),
        other => panic!("{other:?}"),
    }
    assert_eq!(found.undo, Undoable::No);
}

#[tokio::test]
async fn reading_gives_the_words_as_untrusted_mail_private_to_the_space() {
    let (provider, _store, _dir) = world().await;
    let outcome = provider
        .perform(&call("mail.thread.read", threads(&[2]), &[]))
        .await
        .expect("read");
    let value = outcome.value.expect("a value");
    match &value.value {
        Output::Text(text) => {
            assert!(
                text.contains("Quarterly report") && text.contains("The numbers are attached."),
                "{text}"
            );
            assert!(text.contains("ada@b.c"));
        }
        other => panic!("{other:?}"),
    }
    let label = serde_json::to_value(&value).expect("json")["label"].clone();
    assert_eq!(label["integrity"], "untrusted");
    assert_eq!(
        label["confidentiality"],
        serde_json::json!({ "kind": "private", "v": ["work"] })
    );
    assert_eq!(label["classes"], serde_json::json!(["mail"]));
    assert_eq!(outcome.undo, Undoable::No);
}

/// Each thing opened, as the URI it is handed over by, with the token it came with.
type Opened = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// An opener that writes down what it is asked to show.
fn recording() -> (Opened, Opener) {
    let opened: Opened = Arc::default();
    let seen = opened.clone();
    let opener = Opener::new(move |ask, token| {
        seen.lock()
            .expect("opened")
            .push((ask.uri(), token.map(str::to_owned)));
        Ok(())
    });
    (opened, opener)
}

/// The launcher's Enter on a person: a new message to them goes to the window, and the answer is
/// nothing to show. The link reads back as the one address, whatever it holds.
#[tokio::test]
async fn opening_a_contact_writes_to_them_in_the_window() {
    let (opened, opener) = recording();
    let (provider, store, _dir) = world_opening(opener).await;
    befriend(&store).await;
    let mut launched = call(
        "mail.contact.open",
        Target::Entities(vec![id("mail.contact", "accounting@example.test")]),
        &[],
    );
    launched.activation = Some("launcher-token-2".to_owned());
    let outcome = provider.perform(&launched).await.expect("opened");
    assert!(
        outcome.value.is_none() && outcome.said.is_none() && outcome.undo == Undoable::No,
        "{outcome:?}"
    );
    assert_eq!(
        *opened.lock().expect("opened"),
        [(
            "mailto:accounting@example.test".to_owned(),
            Some("launcher-token-2".to_owned())
        )]
    );
    let nobody = provider
        .perform(&call(
            "mail.contact.open",
            Target::Entities(vec![id("mail.contact", "nobody@example.test")]),
            &[],
        ))
        .await;
    assert!(matches!(nobody, Err(AppRefusal::NotFound(_))), "{nobody:?}");
    assert_eq!(opened.lock().expect("opened").len(), 1);

    for odd in [
        "a&b?c@example.test",
        "100%#x@example.test",
        "o'neil@example.test",
    ] {
        let link = ask::Mailto::to(odd);
        assert_eq!(
            link.link()
                .to
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            [odd]
        );
        let read = ask::Mailto::parse(&link.uri()).expect("a link");
        assert_eq!(read.link(), link.link());
    }
}

/// The launcher's Enter on a mail hit: the conversation goes to the window, and the answer is
/// nothing to show.
#[tokio::test]
async fn opening_hands_the_conversation_to_the_window_and_answers_nothing() {
    let (opened, opener) = recording();
    let (provider, _store, _dir) = world_opening(opener).await;
    let outcome = provider
        .perform(&call("mail.thread.open", threads(&[2]), &[]))
        .await
        .expect("opened");
    assert_eq!(
        *opened.lock().expect("opened"),
        [(ask::Thread(thread_of(2)).uri(), None)]
    );
    assert_eq!(outcome.undo, Undoable::No);
    assert!(
        outcome.value.is_none() && outcome.said.is_none(),
        "{outcome:?}"
    );
    assert_eq!(outcome.follow, crate::intents::wire::Follow::Nothing);

    let gone = provider
        .perform(&call("mail.thread.open", threads(&[99]), &[]))
        .await;
    assert!(matches!(gone, Err(AppRefusal::NotFound(_))), "{gone:?}");
    let two = provider
        .perform(&call("mail.thread.open", threads(&[1, 2]), &[]))
        .await;
    assert!(matches!(two, Err(AppRefusal::Unsupported)), "{two:?}");
    assert_eq!(
        opened.lock().expect("opened").len(),
        1,
        "a refusal opened something"
    );

    // The launcher's token goes to the window with the conversation.
    let mut launched = call("mail.thread.open", threads(&[3]), &[]);
    launched.activation = Some("launcher-token-1".to_owned());
    provider.perform(&launched).await.expect("opened");
    assert_eq!(
        opened.lock().expect("opened").last(),
        Some(&(
            ask::Thread(thread_of(3)).uri(),
            Some("launcher-token-1".to_owned())
        ))
    );

    let (failing, _store, _dir) =
        world_opening(Opener::new(|_, _| Err("no window here".to_owned()))).await;
    let failed = failing
        .perform(&call("mail.thread.open", threads(&[1]), &[]))
        .await;
    assert!(
        matches!(failed, Err(AppRefusal::Failed(ref why)) if why == "no window here"),
        "{failed:?}"
    );
}

#[tokio::test]
async fn a_preview_is_the_subject_and_the_newest_messages() {
    let (provider, _store, _dir) = world().await;
    match provider
        .preview(&id("mail.thread", thread_of(1).as_uuid()))
        .await
    {
        Preview::Thread { subject, messages } => {
            assert_eq!(subject.value, "Lunch on Friday");
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].snippet.value, "Shall we eat at noon?");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        provider
            .preview(&id("mail.thread", uuid::Uuid::from_u128(9)))
            .await,
        Preview::None
    );
}

#[tokio::test]
async fn a_draft_is_saved_and_discarded_by_its_token() {
    let (provider, store, _dir) = world().await;
    let outcome = provider
        .perform(&call(
            "mail.draft.create",
            Target::Nothing,
            &[
                ("to", text("ada@b.c, Bob <bob@b.c>")),
                ("subject", text("Hello")),
                ("body", text("Hi there")),
            ],
        ))
        .await
        .expect("drafted");
    let draft = match outcome.value.as_ref().expect("a value").value.clone() {
        Output::Entities(ids) => ids[0]
            .key
            .parse::<uuid::Uuid>()
            .map(DraftId::from_uuid)
            .expect("a draft id"),
        other => panic!("{other:?}"),
    };
    let stored = draft_of(&store, draft).await.expect("saved");
    assert_eq!(stored.subject, "Hello");
    assert_eq!(stored.to.len(), 2);
    assert!(stored.text.contains("Hi there"));
    assert_eq!(
        stored.state,
        SendState::Editing,
        "a draft is sent by nobody"
    );

    assert_eq!(provider.undo(&token_of(&outcome)).await, Ok(()));
    assert!(
        draft_of(&store, draft).await.is_none(),
        "the draft is still there"
    );
    assert_eq!(
        provider.undo(&token_of(&outcome)).await,
        Err(UndoFault::Gone)
    );
}

async fn no_drafts(store: &Store) -> bool {
    seed::count(store, seed::Table::Draft).await == 0
}

fn sent_args() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        ("to", text("ada@b.c")),
        ("subject", text("Lunch?")),
        ("body", text("Noon on Friday.")),
    ]
}

#[tokio::test]
async fn a_send_is_queued_and_can_be_taken_back_to_a_draft_until_it_is_delivered() {
    let (provider, store, _dir) = world().await;
    let outcome = provider
        .perform(&call("mail.message.send", Target::Nothing, &sent_args()))
        .await
        .expect("queued");
    assert_eq!(outcome.said.as_deref(), Some("Queued for delivery"));
    let token = token_of(&outcome);
    let draft = match Token::parse(&token) {
        Some(Token::Unsend(drafts)) => match drafts.as_slice() {
            [draft] => *draft,
            more => panic!("{more:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(
        draft_of(&store, draft).await.expect("kept").state,
        SendState::Queued
    );
    assert!(
        seed::outbox_ops(&store, &acct_account())
            .await
            .iter()
            .any(|op| matches!(op, ProtoOp::Submit { .. })),
        "nothing waits in the outbox"
    );

    assert_eq!(provider.undo(&token).await, Ok(()));
    assert_eq!(
        draft_of(&store, draft).await.expect("kept").state,
        SendState::Editing
    );
}

#[tokio::test]
async fn what_a_send_would_send_is_shown_before_it_is() {
    let (provider, store, _dir) = world().await;
    let preview = provider
        .dry_run(&call("mail.message.send", Target::Nothing, &sent_args()))
        .await
        .expect("a preview");
    match preview {
        Preview::Message { to, subject, body } => {
            assert_eq!(
                to.iter().map(|t| t.value.as_str()).collect::<Vec<_>>(),
                ["ada@b.c"]
            );
            assert_eq!(subject.value, "Lunch?");
            assert_eq!(body.value, "Noon on Friday.");
        }
        other => panic!("{other:?}"),
    }
    assert!(no_drafts(&store).await, "a preview made a draft");
}

/// Flow (c): a recipient an agent lifted from a message is shown on the confirmation sheet as
/// somebody else's words, and what the person typed as theirs.
#[tokio::test]
async fn a_preview_carries_each_arguments_label_on() {
    let (provider, _store, _dir) = world().await;
    let preview = provider
        .dry_run(&call_labelled(
            "mail.message.send",
            Target::Nothing,
            &[
                ("to", text("ada@b.c, eve@evil.example"), lifted()),
                ("body", text("Noon on Friday."), typed()),
            ],
        ))
        .await
        .expect("a preview");
    let Preview::Message { to, subject, body } = preview else {
        panic!("{preview:?}");
    };
    assert_eq!(to.len(), 2);
    for recipient in &to {
        assert_eq!(
            serde_json::to_value(&recipient.label).expect("json"),
            lifted()
        );
    }
    assert_eq!(serde_json::to_value(&body.label).expect("json"), typed());
    assert_eq!(
        subject.label,
        Label::own(DESKTOP_ID),
        "no subject was given: mailo's empty one"
    );
}

async fn befriend(store: &Store) {
    let mut write = store.write().await.expect("a write");
    mail_core::contacts::add(&mut write, "accounting@example.test", Some("Accounting"))
        .await
        .expect("contact");
    write.commit().await.expect("commit");
}

#[tokio::test]
async fn a_contact_search_finds_people_in_the_book_and_labels_them_the_persons_own() {
    let (provider, store, _dir) = world().await;
    befriend(&store).await;
    let outcome = provider
        .perform(&call(
            "mail.contact.search",
            Target::Nothing,
            &[("query", text("account"))],
        ))
        .await
        .expect("searched");
    assert_eq!(outcome.said.as_deref(), Some("Found 1 contact"));
    let found = outcome.value.expect("a value");
    assert_eq!(
        found.value,
        Output::Entities(vec![id("mail.contact", "accounting@example.test")])
    );
    assert_eq!(found.label, Label::contacts("work"));
    assert_eq!(found.label.integrity(), Integrity::Trusted);
    let none = provider
        .perform(&call(
            "mail.contact.search",
            Target::Nothing,
            &[("query", text("zebra"))],
        ))
        .await
        .expect("searched");
    assert_eq!(none.value.map(|v| v.value), Some(Output::Entities(vec![])));
}

fn forward_to(contact: &str, label: serde_json::Value, ns: &[u128]) -> Invocation {
    call_labelled(
        "mail.message.forward",
        threads(ns),
        &[(
            "to",
            serde_json::json!({ "kind": "entity", "v": { "app": DESKTOP_ID, "kind": "mail.contact", "key": contact } }),
            label,
        )],
    )
}

/// Flow (a): forward two conversations to a contact, and take both back with one token.
#[tokio::test]
async fn a_forward_queues_one_message_a_conversation_and_one_token_takes_them_all_back() {
    let (provider, store, _dir) = world().await;
    befriend(&store).await;
    let outcome = provider
        .perform(&forward_to("accounting@example.test", typed(), &[1, 2]))
        .await
        .expect("queued");
    assert_eq!(
        outcome.said.as_deref(),
        Some("2 forwards queued for delivery")
    );
    let token = token_of(&outcome);
    let Some(Token::Unsend(drafts)) = Token::parse(&token) else {
        panic!("{token}");
    };
    assert_eq!(drafts.len(), 2);
    let mut subjects = Vec::new();
    for draft in &drafts {
        let draft = draft_of(&store, *draft).await.expect("kept");
        assert_eq!(draft.state, SendState::Queued);
        assert_eq!(
            draft
                .to
                .iter()
                .map(|a| a.email.as_str())
                .collect::<Vec<_>>(),
            ["accounting@example.test"]
        );
        subjects.push(draft.subject);
    }
    assert_eq!(subjects, ["Fwd: Lunch on Friday", "Fwd: Quarterly report"]);

    assert_eq!(provider.undo(&token).await, Ok(()));
    for draft in &drafts {
        assert_eq!(
            draft_of(&store, *draft).await.expect("kept").state,
            SendState::Editing
        );
    }
    assert_eq!(
        provider.undo(&token).await,
        Err(UndoFault::Gone),
        "taken back once"
    );
}

#[tokio::test]
async fn what_a_forward_would_send_is_shown_with_the_mail_labelled_as_mail() {
    let (provider, store, _dir) = world().await;
    befriend(&store).await;
    let preview = provider
        .dry_run(&forward_to("accounting@example.test", lifted(), &[2]))
        .await
        .expect("a preview");
    let Preview::Message { to, subject, body } = preview else {
        panic!("{preview:?}");
    };
    assert_eq!(
        to.iter().map(|t| t.value.as_str()).collect::<Vec<_>>(),
        ["Accounting <accounting@example.test>"]
    );
    // The book's address, chosen by words lifted from mail: the worse of the two.
    assert_eq!(to[0].label.integrity(), Integrity::Untrusted);
    let to_label = serde_json::to_value(&to[0].label).expect("json");
    assert!(
        to_label["sources"]
            .as_array()
            .expect("sources")
            .contains(&serde_json::json!({ "kind": "contacts" }))
    );
    assert_eq!(subject.value, "Fwd: Quarterly report");
    assert_eq!(subject.label, Label::mail("work"));
    assert!(
        body.value.contains("The numbers are attached."),
        "the forwarded words are shown"
    );
    assert_eq!(body.label, Label::mail("work"));
    assert!(no_drafts(&store).await, "a preview made a draft");
}

#[tokio::test]
async fn a_forward_to_someone_not_in_the_book_or_of_nothing_refuses_and_leaves_nothing() {
    let (provider, store, _dir) = world().await;
    befriend(&store).await;
    let stranger = provider
        .perform(&forward_to("eve@evil.example", typed(), &[1]))
        .await;
    assert!(
        matches!(stranger, Err(AppRefusal::NotFound(ref id)) if id.key == "eve@evil.example"),
        "{stranger:?}"
    );
    let gone = provider
        .perform(&forward_to("accounting@example.test", typed(), &[1, 99]))
        .await;
    assert!(matches!(gone, Err(AppRefusal::NotFound(_))), "{gone:?}");
    let typed_address = provider
        .perform(&call(
            "mail.message.forward",
            threads(&[1]),
            &[("to", text("accounting@example.test"))],
        ))
        .await;
    assert!(
        matches!(typed_address, Err(AppRefusal::NeedsParam { ref param, .. }) if param == "to"),
        "{typed_address:?}"
    );
    assert!(no_drafts(&store).await, "a refused forward left a draft");
}

#[test]
fn a_token_for_several_messages_reads_back_as_itself() {
    let drafts = vec![DraftId::generate(), DraftId::generate()];
    let token = Token::Unsend(drafts.clone()).to_string();
    assert_eq!(Token::parse(&token), Some(Token::Unsend(drafts)));
    assert_eq!(Token::parse("unsend-"), None);
    assert_eq!(Token::parse("unsend-x.y"), None);
}

#[tokio::test]
async fn a_send_without_a_recipient_or_a_body_asks_for_them_and_leaves_nothing() {
    let (provider, store, _dir) = world().await;
    for (args, wanted) in [
        (vec![("body", text("Hi"))], "to"),
        (vec![("to", text("ada@b.c"))], "body"),
    ] {
        let refused = provider
            .perform(&call("mail.message.send", Target::Nothing, &args))
            .await;
        assert!(
            matches!(refused, Err(AppRefusal::NeedsParam { ref param, .. }) if param == wanted),
            "{refused:?}"
        );
    }
    let bad = provider
        .perform(&call(
            "mail.message.send",
            Target::Nothing,
            &[("to", text("not an address")), ("body", text("Hi"))],
        ))
        .await;
    assert!(matches!(bad, Err(AppRefusal::Failed(_))), "{bad:?}");
    assert!(no_drafts(&store).await, "a refused send left a draft");
}

#[tokio::test]
async fn the_sending_account_is_asked_for_when_there_is_a_choice() {
    let (provider, store, _dir) = world().await;
    let other = new_account_id();
    seed::add(&store, &other, "two@example.test").await;
    let refused = provider
        .perform(&call("mail.message.send", Target::Nothing, &sent_args()))
        .await;
    assert!(
        matches!(refused, Err(AppRefusal::NeedsParam { ref param, .. }) if param == "from"),
        "{refused:?}"
    );
    let mut named = sent_args();
    named.push(("from", text("nobody@example.test")));
    let refused = provider
        .perform(&call("mail.message.send", Target::Nothing, &named))
        .await;
    assert!(matches!(refused, Err(AppRefusal::Failed(_))), "{refused:?}");
}

#[tokio::test]
async fn what_is_not_ours_is_refused_in_words_the_router_reads() {
    let (provider, _store, _dir) = world().await;
    let refused = provider
        .perform(&call("mail.thread.delete", threads(&[1]), &[]))
        .await;
    assert_eq!(refused, Err(AppRefusal::Unsupported));
    for token in [
        "",
        "stack-x",
        "stack-999",
        "discard-nope",
        "unsend-",
        "other-1",
        "stack",
    ] {
        assert_eq!(
            provider.undo(token).await,
            Err(UndoFault::Gone),
            "{token:?}"
        );
    }
    assert_eq!(
        provider
            .dry_run(&call("mail.thread.archive", threads(&[1]), &[]))
            .await,
        Ok(Preview::None)
    );
    assert!(
        provider
            .suggest(&SuggestAsk {
                action: crate::intents::wire::ActionRef {
                    app: DESKTOP_ID.to_owned(),
                    name: "mail.thread.label".to_owned()
                },
                param: "label".to_owned(),
                typed: String::new(),
            })
            .is_empty()
    );
}

#[tokio::test]
async fn a_window_less_provider_is_looking_at_nothing() {
    let (provider, _store, _dir) = world().await;
    let json = serde_json::to_value(provider.context()).expect("json");
    assert_eq!(json["app"], DESKTOP_ID);
    assert_eq!(json["here"], serde_json::json!({ "kind": "nowhere" }));
    assert_eq!(json["privacy"], "private");
}

/// The window's opener hands the conversation over from inside the provider's executor, which is
/// a tokio runtime under zbus's `tokio` feature: the blocking handoff must not panic there. No
/// window is running in a test, so whether it was taken does not matter: that it answers does.
/// zbus is a dependency only where the session bus is (not macOS or Windows), as is the handoff.
#[cfg(not(any(target_os = "macos", windows)))]
#[test]
fn the_window_handoff_answers_from_inside_zbus_executor() {
    let thread = ask::Thread(thread_of(1));
    let _taken: bool = zbus::block_on(async { super::handed_to_window(&thread, Some("token")) });
}

/// What mail hands the desktop's index is keyed as the intents key the same kinds: a conversation
/// it finds opens as the conversation, and a person as the person.
#[tokio::test]
async fn what_the_index_is_handed_is_keyed_as_the_intents_key_it() {
    let (provider, store, _dir) = world().await;
    befriend(&store).await;
    let found = {
        let mut read = store.read().await.expect("a read");
        mail_core::findable::read(&mut read, Timestamp::now())
            .await
            .expect("read")
    };
    let (conversations, contacts): (Vec<_>, Vec<_>) = found
        .values()
        .partition(|f| f.kind == mail_core::findable::Kind::Conversation);
    assert_eq!((conversations.len(), contacts.len()), (3, 1));
    for found in conversations {
        let named = id(crate::intents::wire::kind_of(found.kind), &found.key);
        assert!(
            matches!(provider.preview(&named).await, Preview::Thread { .. }),
            "{}",
            found.title
        );
    }
    for found in contacts {
        let named = id(crate::intents::wire::kind_of(found.kind), &found.key);
        assert_eq!(
            provider
                .contact_address(&named)
                .await
                .expect("the person")
                .email,
            "accounting@example.test"
        );
    }
}
