//! A JMAP account end to end, against the fake in `jmap_fake`: first sync, incremental sync by
//! `Email/changes`, a local flag change drained as `Email/set`, a send through
//! `EmailSubmission`, and a push waking the watch.
//!
//! Real servers are not reachable from a test. What this proves is that the client does what
//! RFC 8620 and RFC 8621 describe, against a server written from the same pages.

use crate::jmap_fake;
use tokio_util::sync::CancellationToken;

use account_core::Credential;
use account_core::SecretText;
use jiff::Timestamp;
use jmap_fake::{Fake, PASSWORD, USER};
use mail_core::runtime::{JmapEngine, Searched, SyncReport, Woke};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_store::{SqliteStore, Store};
use std::sync::Arc;
use std::time::Duration;

fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000c1"))
}

fn now() -> Timestamp {
    Timestamp::from_second(1_790_000_000).unwrap()
}

fn raw(n: u32, subject: &str, body: &str) -> Vec<u8> {
    format!(
        "From: Ada <ada@example.test>\r\nTo: {USER}\r\nSubject: {subject}\r\n\
         Message-ID: <m{n}@example.test>\r\nDate: Mon, 01 Sep 2026 09:0{n}:00 +0000\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n"
    )
    .into_bytes()
}

struct Setup {
    fake: Fake,
    store: Arc<SqliteStore>,
    engine: JmapEngine,
    _dir: tempfile::TempDir,
}

async fn setup() -> Setup {
    let fake = jmap_fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::in_memory(dir.path()).unwrap());
    let preset = presets::jmap(USER, fake.session_url().parse().unwrap(), HttpAuth::Basic);
    mail_store::testing::seed_account_plan(&store, acct_account(), USER, &preset.plan, Some(now()));
    let secrets: mail_core::secrets::Vault = mail_core::secrets::Vault::in_memory();
    for purpose in [
        mail_core::secrets::Slot::IncomingPassword,
        mail_core::secrets::Slot::OutgoingPassword,
    ] {
        secrets
            .blocking_set(
                &mail_core::secrets::Entry::new(&acct_account(), purpose),
                &Credential::Password(SecretText::new(PASSWORD.to_owned())),
            )
            .unwrap();
    }
    let engine = JmapEngine::new(acct_account(), preset.plan, store.clone(), secrets).unwrap();
    Setup {
        fake,
        store,
        engine,
        _dir: dir,
    }
}

async fn pass(setup: &mut Setup) -> SyncReport {
    let cancel = CancellationToken::new();
    let report = whole(&mut setup.engine, &cancel).await;
    assert!(report.needs_attention.is_empty(), "{report:?}");
    report
}

/// A whole pass, with nothing done to what arrived before the outbox drains.
async fn whole(engine: &mut JmapEngine, cancel: &CancellationToken) -> SyncReport {
    let midway = engine.pass_until_outbox(cancel, now()).await.unwrap();
    engine.outbox(cancel, now(), midway).await
}

/// A pass whose arrivals are all called junk, as the junk filter would: each is sent to Spam
/// before the outbox drains.
async fn pass_calling_arrivals_junk(setup: &mut Setup) -> SyncReport {
    let cancel = CancellationToken::new();
    let midway = setup
        .engine
        .pass_until_outbox(&cancel, now())
        .await
        .unwrap();
    let caps = midway.caps.clone().expect("the mailboxes are known by now");
    for id in &midway.report.arrived {
        let message = setup.store.message(*id).unwrap();
        let thread = setup.store.thread(message.thread).unwrap();
        let messages: Vec<Message> = thread
            .messages
            .iter()
            .map(|id| setup.store.message(*id).unwrap())
            .collect();
        let applied = Op::Spam.apply(
            &Target::Messages(vec![message.id]),
            &thread,
            &messages,
            &caps,
            now(),
        );
        setup
            .store
            .commit(&applied.into_commit(message.account.clone(), now(), true))
            .unwrap();
    }
    let report = setup.engine.outbox(&cancel, now(), midway).await;
    assert!(report.needs_attention.is_empty(), "{report:?}");
    report
}

/// The seeded message `n`, as the store holds it.
fn held(store: &SqliteStore, n: u32) -> Option<Message> {
    by_message_id(store, &format!("m{n}@example.test"))
}

/// The message with this `Message-ID`, as the store holds it.
fn by_message_id(store: &SqliteStore, rfc_id: &str) -> Option<Message> {
    let id = store
        .message_by_rfc_id(
            acct_account(),
            &mail_domain::RfcMessageId::parse(rfc_id).unwrap(),
        )
        .unwrap()?;
    Some(store.message(id).unwrap())
}

fn label_names(store: &SqliteStore, message: &Message) -> Vec<String> {
    let known = store.labels(message.account.clone()).unwrap();
    message
        .labels
        .iter()
        .map(|l| {
            known
                .iter()
                .find(|label| label.id == *l)
                .expect("a label of the message")
                .name
                .clone()
        })
        .collect()
}

/// Seed: two in the inbox (one read and starred), one under the label Work, one draft.
fn seed(fake: &Fake) -> Vec<String> {
    let mut state = fake.state.lock().unwrap();
    vec![
        state.deliver(
            &raw(1, "Hello", "about pelicans"),
            &["mbI"],
            &[],
            "2026-09-01T09:01:00Z",
        ),
        state.deliver(
            &raw(2, "Lunch", "about sandwiches"),
            &["mbI"],
            &["$seen", "$flagged"],
            "2026-09-01T09:02:00Z",
        ),
        state.deliver(
            &raw(3, "Report", "about budgets"),
            &["mbW"],
            &["$seen"],
            "2026-09-01T09:03:00Z",
        ),
        state.deliver(
            &raw(4, "Unfinished", "draft"),
            &["mbD"],
            &["$draft"],
            "2026-09-01T09:04:00Z",
        ),
    ]
}

#[tokio::test]
async fn a_first_sync_fetches_headers_then_bodies_and_files_by_mailbox() {
    let mut s = setup().await;
    seed(&s.fake);
    let report = pass(&mut s).await;
    // Three followed emails; the draft is not synced, as an IMAP Drafts folder is not.
    assert_eq!((report.headers_fetched, report.bodies_fetched), (3, 3));
    assert_eq!(report.arrived.len(), 3);
    assert!(held(&s.store, 4).is_none());

    let hello = held(&s.store, 1).unwrap();
    assert_eq!(hello.mailbox, MailboxRole::Inbox);
    assert_eq!(
        (hello.read, hello.star),
        (ReadState::Unread, Star::Unstarred)
    );
    // The body is the message's own text, from the downloaded RFC 5322 bytes.
    assert!(matches!(&hello.body, Body::Present { text: Some(t), .. } if t.contains("pelicans")));
    let lunch = held(&s.store, 2).unwrap();
    assert_eq!((lunch.read, lunch.star), (ReadState::Read, Star::Starred));
    let report_ = held(&s.store, 3).unwrap();
    assert_eq!(report_.mailbox, MailboxRole::Archive);
    assert_eq!(label_names(&s.store, &report_), vec!["Work".to_owned()]);

    // The mailboxes became folders, the roles capabilities, and push was noticed.
    let folders = s.store.folders(acct_account()).unwrap();
    assert!(folders.iter().any(|f| f.path == "Work"));
    assert!(s.engine.pushes());
    // Paged listing (the fake pages by two) and chunked gets (two per get) both happened.
    assert!(s.fake.calls("Email/query").len() >= 2);
    assert!(
        s.fake
            .calls("Email/get")
            .iter()
            .all(|a| a["ids"].as_array().is_none_or(|ids| ids.len() <= 2))
    );
    assert_eq!(
        s.store.cursor(&s.engine.mailbox()).unwrap(),
        Some(SyncCursor::Jmap {
            email_state: s.fake.state.lock().unwrap().email_state(),
            mailbox_state: "m1".to_owned()
        })
    );
}

#[tokio::test]
async fn what_the_pass_is_told_arrived_can_be_acted_on_before_the_outbox_drains() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    let report = pass_calling_arrivals_junk(&mut s).await;
    assert_eq!(
        report.arrived.len(),
        3,
        "told of every email the pass stored"
    );
    assert_eq!(report.outbox_settled, 3, "the moves left in the same pass");
    for (n, id) in [(1, &ids[0]), (2, &ids[1])] {
        assert_eq!(held(&s.store, n).unwrap().mailbox, MailboxRole::Spam);
        let in_boxes = s
            .fake
            .state
            .lock()
            .unwrap()
            .email(id)
            .unwrap()
            .mailboxes
            .clone();
        assert_eq!(in_boxes, ["mbJ".to_owned()], "message {n} on the server");
    }
}

#[tokio::test]
async fn a_later_sync_asks_what_changed_and_lists_nothing() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let listings_before = listings(&s.fake);

    {
        let mut state = s.fake.state.lock().unwrap();
        // Read on a phone, archived elsewhere, deleted elsewhere, and a new arrival.
        state.touch(&ids[0], |e| e.keywords.push("$seen".to_owned()));
        state.touch(&ids[1], |e| e.mailboxes = vec!["mbA".to_owned()]);
        state.destroy(&ids[2]);
        state.deliver(
            &raw(5, "New", "about owls"),
            &["mbI"],
            &[],
            "2026-09-02T09:00:00Z",
        );
    }
    let report = pass(&mut s).await;
    assert_eq!((report.headers_fetched, report.bodies_fetched), (1, 1));
    assert_eq!(held(&s.store, 1).unwrap().read, ReadState::Read);
    assert_eq!(held(&s.store, 2).unwrap().mailbox, MailboxRole::Archive);
    assert!(held(&s.store, 3).is_none());
    assert_eq!(held(&s.store, 5).unwrap().mailbox, MailboxRole::Inbox);
    // `Email/changes` answered it; the only query was the count, which lists no ids.
    assert!(!s.fake.calls("Email/changes").is_empty());
    assert_eq!(listings(&s.fake), listings_before);
}

/// Queries that listed ids, as opposed to asking for the count alone.
fn listings(fake: &Fake) -> usize {
    fake.calls("Email/query")
        .iter()
        .filter(|a| a["limit"].as_u64() != Some(0))
        .count()
}

#[tokio::test]
async fn a_flag_changed_here_reaches_the_server_as_a_patch() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let hello = held(&s.store, 1).unwrap();
    s.store
        .apply(
            acct_account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::MessageStar(hello.id, Star::Starred)],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();
    s.store
        .enqueue(
            acct_account(),
            RemoteIntent::SetFlags {
                messages: vec![hello.id],
                read: None,
                star: Some(Star::Starred),
            },
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::MessageStar(hello.id, Star::Unstarred)],
            },
            now(),
        )
        .unwrap();
    let report = pass(&mut s).await;
    assert_eq!(report.outbox_settled, 1);
    let sets = s.fake.calls("Email/set");
    let mut want = serde_json::Map::new();
    want.insert(
        ids[0].clone(),
        serde_json::json!({ "keywords/$flagged": true }),
    );
    assert_eq!(
        sets.last().unwrap()["update"],
        serde_json::Value::Object(want)
    );
    let keywords = s
        .fake
        .state
        .lock()
        .unwrap()
        .email(&ids[0])
        .unwrap()
        .keywords
        .clone();
    assert!(keywords.contains(&"$flagged".to_owned()));
    // And the next pass leaves it starred rather than undoing it.
    pass(&mut s).await;
    assert_eq!(held(&s.store, 1).unwrap().star, Star::Starred);
}

/// A copy within one account is the same email in one more mailbox: the target added to its
/// `mailboxIds` by a patch, the inbox left, and still one message here after the next sync.
#[tokio::test]
async fn a_copy_to_a_folder_adds_the_mailbox_and_keeps_the_rest() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let hello = held(&s.store, 1).unwrap();
    let work = s
        .store
        .labels(acct_account())
        .unwrap()
        .into_iter()
        .find(|l| l.name == "Work")
        .expect("the Work mailbox, as a label")
        .id;
    let thread = s.store.thread(hello.thread).unwrap();
    let caps = AccountCaps {
        archive: ArchiveMeans::DropInbox,
        ..presets::jmap(
            USER,
            "https://unused.example".parse().unwrap(),
            HttpAuth::Basic,
        )
        .expected_caps
    };
    let applied = Op::Copy(work).apply(
        &Target::Threads(vec![hello.thread]),
        &thread,
        std::slice::from_ref(&hello),
        &caps,
        now(),
    );
    s.store
        .apply(acct_account(), &applied.forward, jiff::Timestamp::now())
        .unwrap();
    s.store
        .enqueue(
            acct_account(),
            applied.remote.expect("a copy the server is told of"),
            &applied.inverse,
            now(),
        )
        .unwrap();
    let held_before = s.store.count(&Filter::All, now()).unwrap();

    let report = pass(&mut s).await;
    assert_eq!(report.outbox_settled, 1);
    let mut want = serde_json::Map::new();
    want.insert(
        ids[0].clone(),
        serde_json::json!({ "mailboxIds/mbW": true }),
    );
    assert_eq!(
        s.fake.calls("Email/set").last().unwrap()["update"],
        serde_json::Value::Object(want)
    );
    let mut on_server = s
        .fake
        .state
        .lock()
        .unwrap()
        .email(&ids[0])
        .unwrap()
        .mailboxes
        .clone();
    on_server.sort();
    assert_eq!(on_server, ["mbI", "mbW"]);
    // The sync after it reads both mailboxes back and holds one message, in the inbox and Work.
    pass(&mut s).await;
    assert_eq!(s.store.count(&Filter::All, now()).unwrap(), held_before);
    let hello = held(&s.store, 1).unwrap();
    assert_eq!(hello.mailbox, MailboxRole::Inbox);
    assert_eq!(label_names(&s.store, &hello), ["Work"]);
}

#[tokio::test]
async fn a_send_is_imported_submitted_with_every_recipient_and_filed_in_sent() {
    let mut s = setup().await;
    pass(&mut s).await;
    // Frozen bytes carry no Bcc header; the envelope carries the blind recipient.
    let frozen = format!(
        "From: {USER}\r\nTo: ada@example.test\r\nSubject: Minutes\r\n\
         Message-ID: <sent1@example.test>\r\nDate: Mon, 01 Sep 2026 10:00:00 +0000\r\n\r\nhere\r\n"
    );
    let blob = s.store.blobs().put(frozen.as_bytes()).unwrap();
    s.store
        .enqueue(
            acct_account(),
            RemoteIntent::Send {
                draft: DraftId::generate(),
                raw: blob,
                mail_from: USER.to_owned(),
                rcpt_to: vec![
                    "ada@example.test".to_owned(),
                    "blind@example.test".to_owned(),
                ],
                delivery: mail_domain::DeliveryReport::Unrequested,
            },
            &Patch {
                id: ChangeId::generate(),
                changes: vec![],
            },
            now(),
        )
        .unwrap();
    let report = pass(&mut s).await;
    assert_eq!(report.submitted, 1);
    // What went up is the frozen message — sealed, where compose sealed it — with only its
    // `Date` set to when it left, exactly as the SMTP path sends it.
    let uploaded: Vec<Vec<u8>> = s
        .fake
        .state
        .lock()
        .unwrap()
        .blobs
        .iter()
        .filter(|(id, _)| id.starts_with('U'))
        .map(|(_, raw)| raw.clone())
        .collect();
    assert_eq!(
        uploaded,
        vec![email_headers::date::replace(
            frozen.as_bytes(),
            now().into()
        )]
    );
    let (submitted, email) = {
        let state = s.fake.state.lock().unwrap();
        let submitted = state.submitted.clone();
        let email = state.email(&submitted[0].email).cloned().unwrap();
        (submitted, email)
    };
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].identity, "I1");
    assert_eq!(submitted[0].mail_from, USER);
    assert_eq!(
        submitted[0].rcpt_to,
        vec![
            "ada@example.test".to_owned(),
            "blind@example.test".to_owned()
        ]
    );
    // Moved from Drafts to Sent on success, and no longer a draft.
    assert_eq!(email.mailboxes, vec!["mbS".to_owned()]);
    assert!(!email.keywords.contains(&"$draft".to_owned()));
    // The next pass brings the sent copy in, filed as Sent.
    pass(&mut s).await;
    assert_eq!(
        by_message_id(&s.store, "sent1@example.test").map(|m| m.mailbox),
        Some(MailboxRole::Sent)
    );
}

#[tokio::test]
async fn a_push_with_a_new_state_wakes_the_watch() {
    let mut s = setup().await;
    seed(&s.fake);
    pass(&mut s).await;
    let fake = s.fake.clone();
    // The stream opens with the current state, which is not news; then mail arrives.
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let state = {
            let mut state = fake.state.lock().unwrap();
            state.deliver(
                &raw(6, "Pushed", "hello"),
                &["mbI"],
                &[],
                "2026-09-03T09:00:00Z",
            );
            state.email_state()
        };
        fake.push_state(&state);
    });
    let cancel = CancellationToken::new();
    let woke = tokio::time::timeout(
        Duration::from_secs(10),
        s.engine.wait(&cancel, Duration::from_secs(3600)),
    )
    .await
    .expect("the push should wake the wait long before the poll interval")
    .unwrap();
    assert_eq!(woke, Woke::Mail);
    let report = pass(&mut s).await;
    assert_eq!(report.headers_fetched, 1);
    assert!(held(&s.store, 6).is_some());
}

#[tokio::test]
async fn a_refused_password_stops_the_pass_and_says_so() {
    let mut s = setup().await;
    let secrets: mail_core::secrets::Vault = mail_core::secrets::Vault::in_memory();
    secrets
        .blocking_set(
            &mail_core::secrets::Entry::new(
                &acct_account(),
                mail_core::secrets::Slot::IncomingPassword,
            ),
            &Credential::Password(SecretText::new("wrong".to_owned())),
        )
        .unwrap();
    let plan = presets::jmap(USER, s.fake.session_url().parse().unwrap(), HttpAuth::Basic).plan;
    s.engine = JmapEngine::new(acct_account(), plan, s.store.clone(), secrets).unwrap();
    let cancel = CancellationToken::new();
    let report = whole(&mut s.engine, &cancel).await;
    assert!(report.verdict.reauth, "{report:?}");
}

/// "Delete forever" as the window does it: the deletion queued while the store still knows the
/// email's id, then the message removed here.
fn delete_forever(store: &SqliteStore, message: &Message) {
    let thread = store.thread(message.thread).unwrap();
    let messages: Vec<Message> = thread
        .messages
        .iter()
        .map(|id| store.message(*id).unwrap())
        .collect();
    // Destroying is queued whatever the capabilities say.
    let caps = presets::jmap(
        USER,
        "https://jmap.example.test/".parse().unwrap(),
        HttpAuth::Basic,
    )
    .expected_caps;
    let applied = Op::Destroy.apply(
        &Target::Threads(vec![message.thread]),
        &thread,
        &messages,
        &caps,
        now(),
    );
    store
        .enqueue(
            acct_account(),
            applied.remote.expect("in Trash"),
            &applied.inverse,
            now(),
        )
        .unwrap()
        .expect("queued");
    store
        .apply(acct_account(), &applied.forward, jiff::Timestamp::now())
        .unwrap();
}

fn all() -> MailboxRef {
    MailboxRef {
        account: acct_account(),
        path: JMAP_ALL.to_owned(),
    }
}

#[tokio::test]
async fn deleting_forever_from_trash_destroys_the_email_on_the_server() {
    let mut s = setup().await;
    let trashed = s.fake.state.lock().unwrap().deliver(
        &raw(5, "Old news", "nobody wants this"),
        &["mbT"],
        &["$seen"],
        "2026-09-01T09:05:00Z",
    );
    pass(&mut s).await;
    let message = held(&s.store, 5).expect("synced into Trash");
    assert_eq!(message.mailbox, MailboxRole::Trash);

    delete_forever(&s.store, &message);
    assert!(held(&s.store, 5).is_none(), "gone here at once");
    let report = pass(&mut s).await;
    assert_eq!(report.outbox_settled, 1);

    // RFC 8621 §4.6: one Email/set whose destroy names exactly that email.
    let sets = s.fake.calls("Email/set");
    assert_eq!(
        sets.last().unwrap()["destroy"],
        serde_json::json!([trashed.clone()])
    );
    assert!(s.fake.state.lock().unwrap().email(&trashed).is_none());
    // And it stays gone: the next pass neither fetches it back nor keeps its id.
    pass(&mut s).await;
    assert!(held(&s.store, 5).is_none());
    assert!(
        !s.store
            .remote_refs(&all())
            .unwrap()
            .contains(&RemoteRef::Jmap {
                email_id: trashed.into()
            })
    );
}

#[tokio::test]
async fn an_email_filed_elsewhere_meanwhile_is_not_destroyed_and_comes_back() {
    let mut s = setup().await;
    let trashed = s.fake.state.lock().unwrap().deliver(
        &raw(6, "Changed my mind", "keep me"),
        &["mbT"],
        &[],
        "2026-09-01T09:06:00Z",
    );
    pass(&mut s).await;
    let message = held(&s.store, 6).expect("synced into Trash");
    delete_forever(&s.store, &message);
    // Another client restores it to the inbox before this one's deletion is sent.
    s.fake
        .state
        .lock()
        .unwrap()
        .touch(&trashed, |email| email.mailboxes = vec!["mbI".to_owned()]);

    let cancel = CancellationToken::new();
    let report = whole(&mut s.engine, &cancel).await;
    assert!(
        report
            .needs_attention
            .iter()
            .any(|why| why.contains("only in Trash")),
        "{report:?}"
    );
    assert!(
        !s.fake
            .calls("Email/set")
            .iter()
            .any(|set| set["destroy"].as_array().is_some_and(|d| !d.is_empty())),
        "nothing was destroyed"
    );
    assert!(s.fake.state.lock().unwrap().email(&trashed).is_some());
    // Refused, the kept id goes, and a sync shows the email where the server has it.
    pass(&mut s).await;
    assert_eq!(
        held(&s.store, 6).map(|m| m.mailbox),
        Some(MailboxRole::Inbox)
    );
}

#[tokio::test]
async fn a_search_of_the_server_is_an_email_query_and_keeps_headers_once() {
    let mut s = setup().await;
    seed(&s.fake);
    s.fake.state.lock().unwrap().deliver(
        &raw(5, "Lunch again", "more sandwiches"),
        &["mbA"],
        &[],
        "2026-09-01T09:05:00Z",
    );
    // Nothing synced yet: only the server can find these.
    let sandwiches = Filter::Text(TextMatch::Contains("sandwiches".to_owned()));
    let Searched::Found(hits) = s.engine.search_jmap(&sandwiches, &[], now()).await.unwrap() else {
        panic!("the search was not asked");
    };
    assert_eq!((hits.messages.len(), hits.fetched, hits.more), (2, 2, 0));
    let query = s.fake.calls("Email/query").pop().unwrap();
    assert_eq!(
        query["filter"],
        serde_json::json!({ "operator": "AND", "conditions": [
            { "inMailboxOtherThan": ["mbD", "mbJ"] },
            { "operator": "AND", "conditions": [{ "text": "sandwiches" }] },
        ] }),
        "kept to what a sync follows"
    );
    assert_eq!(query["sort"][0]["property"], "receivedAt");
    let lunch = held(&s.store, 2).unwrap();
    assert_eq!(lunch.body, Body::Absent, "a search fetches no body");
    assert_eq!((lunch.read, lunch.star), (ReadState::Read, Star::Starred));
    assert!(held(&s.store, 5).is_some());
    assert!(
        held(&s.store, 1).is_none(),
        "what did not match is not fetched"
    );
    let threads: Vec<ThreadId> = [2, 5]
        .iter()
        .map(|n| held(&s.store, *n).unwrap().thread)
        .collect();
    assert_eq!(s.store.found_in(&threads).unwrap(), threads);

    // Again: both are held, so nothing is fetched and nothing is kept twice.
    let gets = s.fake.calls("Email/get").len();
    let Searched::Found(again) = s.engine.search_jmap(&sandwiches, &[], now()).await.unwrap()
    else {
        panic!("the search was not asked");
    };
    assert_eq!((again.messages.clone(), again.fetched), (hits.messages, 0));
    assert_eq!(
        s.fake.calls("Email/get").len(),
        gets,
        "no header fetched again"
    );
    assert_eq!(s.store.count(&Filter::All, now()).unwrap(), 2);
}

#[tokio::test]
async fn a_relative_date_is_fixed_against_the_clock_before_the_server_is_asked() {
    let mut s = setup().await;
    seed(&s.fake);
    let recent = Filter::And(vec![
        Filter::NewerThan(7),
        Filter::Text(TextMatch::Contains("sandwiches".to_owned())),
    ]);
    let said = s.engine.search_jmap(&recent, &[], now()).await.unwrap();
    assert!(matches!(said, Searched::Found(_)), "{said:?}");
    let query = s.fake.calls("Email/query").pop().unwrap();
    assert!(
        query["filter"].to_string().contains("after"),
        "no date was asked: {}",
        query["filter"]
    );
}

#[tokio::test]
async fn a_search_the_server_cannot_answer_faithfully_is_not_sent() {
    let mut s = setup().await;
    let pinned = Filter::And(vec![
        Filter::Pinned,
        Filter::Text(TextMatch::Contains("sandwiches".to_owned())),
    ]);
    let said = s.engine.search_jmap(&pinned, &[], now()).await.unwrap();
    assert!(matches!(said, Searched::Unsaid(_)), "{said:?}");
    assert!(s.fake.calls("Email/query").is_empty());
}

/// A draft's copy kept in Drafts as it changes, one at a time, and gone once it is dropped: the
/// copies found by their Message-ID, and only those, in Drafts and nowhere else.
#[tokio::test]
async fn a_draft_kept_twice_leaves_one_copy_in_drafts_and_dropping_it_leaves_none() {
    let mut s = setup().await;
    let seeded = seed(&s.fake);
    pass(&mut s).await;
    let draft = DraftId::generate();
    let message_id = format!("{draft}@example.test");
    let drafts = MailboxRef {
        account: acct_account(),
        path: "Drafts".to_owned(),
    };
    // The draft being written, whose copy is made from it when the upload runs.
    let identity = IdentityId::generate();
    mail_store::testing::seed_identity_for(
        &s.store,
        identity,
        acct_account(),
        "me@example.test",
        None,
    );
    let write = |store: &SqliteStore, body: &str| {
        let draft = Draft {
            id: draft,
            account: acct_account(),
            identity,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: "Unfinished".to_owned(),
            in_reply_to: None,
            forward_of: None,
            text: format!("{body}\r\n"),
            html: None,
            attachments: vec![],
            receipt: ReceiptRequest::Unrequested,
            openpgp: None,
            smime: None,
            priority: Priority::Normal,
            delivery: DeliveryReport::Unrequested,
            automatic: false,
            state: SendState::Editing,
            updated: now(),
        };
        store
            .apply(
                acct_account(),
                &Patch {
                    id: ChangeId::generate(),
                    changes: vec![Change::DraftUpsert(Box::new(draft))],
                },
                jiff::Timestamp::now(),
            )
            .unwrap();
    };
    let nothing = || Patch {
        id: ChangeId::generate(),
        changes: vec![],
    };
    // The copies of this draft the server holds, as (mailboxes, keywords, bytes).
    let copies = |fake: &Fake| {
        let state = fake.state.lock().unwrap();
        state
            .emails
            .iter()
            .filter_map(|e| {
                let raw = state.blobs.iter().find(|(b, _)| *b == e.blob)?.1.clone();
                // A copy that is not UTF-8 is not one this test uploaded.
                let raw = String::from_utf8(raw).ok()?;
                raw.contains(&message_id)
                    .then(|| (e.mailboxes.clone(), e.keywords.clone(), raw))
            })
            .collect::<Vec<_>>()
    };

    for body in ["first thoughts", "second thoughts"] {
        write(&s.store, body);
        s.store
            .enqueue(
                acct_account(),
                RemoteIntent::KeepDraft {
                    draft,
                    mailbox: drafts.clone(),
                    message_id: message_id.clone(),
                },
                &nothing(),
                now(),
            )
            .unwrap();
        pass(&mut s).await;
    }
    let kept = copies(&s.fake);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let (mailboxes, keywords, raw) = &kept[0];
    assert_eq!(mailboxes, &vec!["mbD".to_owned()]);
    assert!(keywords.contains(&"$draft".to_owned()), "{keywords:?}");
    assert!(raw.contains("second thoughts"), "{raw}");
    // Nothing of it is kept here as a message: the draft is the document.
    assert!(by_message_id(&s.store, &message_id).is_none());

    // The sent message itself, kept in Drafts by a server with no Sent mailbox, carries the same
    // Message-ID and no `$draft`: it is the only copy of what was sent, and is never destroyed.
    let sent = s.fake.state.lock().unwrap().deliver(
        format!(
            "From: {USER}\r\nSubject: Unfinished\r\nMessage-ID: <{message_id}>\r\n\
             Date: Mon, 01 Sep 2026 10:00:00 +0000\r\n\r\nsent\r\n"
        )
        .as_bytes(),
        &["mbD"],
        &["$seen"],
        "2026-09-01T10:00:00Z",
    );
    s.store
        .enqueue(
            acct_account(),
            RemoteIntent::DropDraft {
                draft,
                mailbox: drafts,
                message_id: message_id.clone(),
            },
            &nothing(),
            now(),
        )
        .unwrap();
    pass(&mut s).await;
    let left = copies(&s.fake);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].2.contains("\r\n\r\nsent"), "{left:?}");
    assert!(s.fake.state.lock().unwrap().email(&sent).is_some());
    // Another client's draft in the same folder is not this one's to remove.
    assert!(s.fake.state.lock().unwrap().email(&seeded[3]).is_some());
}

/// "Move to…" as the window does it: `Op::File` under the capabilities the last sync saw, queued
/// while the store still knows where the message is, then applied here.
fn move_to(store: &SqliteStore, message: &Message, folder: &str) {
    let thread = store.thread(message.thread).unwrap();
    let messages: Vec<Message> = thread
        .messages
        .iter()
        .map(|id| store.message(*id).unwrap())
        .collect();
    let caps = store.account_caps(acct_account()).unwrap().expect("synced");
    // The folder's label, made the first time it is filed into, as the window's Move to… does.
    let label = match store
        .labels(acct_account())
        .unwrap()
        .into_iter()
        .find(|l| l.origin == LabelOrigin::Provider && l.name == folder)
    {
        Some(label) => label.id,
        None => {
            let label = Label {
                id: LabelId::generate(),
                account: acct_account(),
                name: folder.to_owned(),
                color: None,
                origin: LabelOrigin::Provider,
            };
            store
                .apply(
                    acct_account(),
                    &Patch {
                        id: ChangeId::generate(),
                        changes: vec![Change::LabelUpsert(label.clone())],
                    },
                    jiff::Timestamp::now(),
                )
                .unwrap();
            label.id
        }
    };
    let applied = Op::File(label).apply(
        &Target::Messages(vec![message.id]),
        &thread,
        &messages,
        &caps,
        now(),
    );
    store
        .enqueue(
            acct_account(),
            applied.remote.expect("filing is said to the server"),
            &applied.inverse,
            now(),
        )
        .unwrap()
        .expect("queued");
    store
        .apply(acct_account(), &applied.forward, jiff::Timestamp::now())
        .unwrap();
}

/// A mailbox with no role, added to the fake's list.
fn add_mailbox(fake: &Fake, id: &str, name: &str) {
    fake.state
        .lock()
        .unwrap()
        .mailboxes
        .push((id.to_owned(), name.to_owned(), None, None));
}

#[tokio::test]
async fn moving_to_a_folder_takes_the_email_out_of_the_inbox_and_into_it() {
    let mut s = setup().await;
    add_mailbox(&s.fake, "mbP", "Projects");
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let hello = held(&s.store, 1).unwrap();
    move_to(&s.store, &hello, "Projects");

    let report = pass(&mut s).await;
    assert_eq!(report.outbox_settled, 1);
    // Out of every mailbox an email is moved between, into the folder; labels are not touched.
    let mut want = serde_json::Map::new();
    want.insert(
        ids[0].clone(),
        serde_json::json!({
            "mailboxIds/mbI": null,
            "mailboxIds/mbA": null,
            "mailboxIds/mbT": null,
            "mailboxIds/mbJ": null,
            "mailboxIds/mbP": true,
        }),
    );
    assert_eq!(
        s.fake.calls("Email/set").last().unwrap()["update"],
        serde_json::Value::Object(want)
    );
    assert_eq!(
        s.fake
            .state
            .lock()
            .unwrap()
            .email(&ids[0])
            .unwrap()
            .mailboxes,
        vec!["mbP".to_owned()]
    );
    // And the next sync keeps it where it was put: filed, under Projects alone.
    pass(&mut s).await;
    let hello = held(&s.store, 1).unwrap();
    assert_eq!(hello.mailbox, MailboxRole::Archive);
    assert_eq!(label_names(&s.store, &hello), vec!["Projects".to_owned()]);
}

#[tokio::test]
async fn moving_keeps_the_labels_an_email_already_had() {
    let mut s = setup().await;
    let both = s.fake.state.lock().unwrap().deliver(
        &raw(5, "Both", "inbox and work"),
        &["mbI", "mbW"],
        &[],
        "2026-09-01T09:05:00Z",
    );
    pass(&mut s).await;
    // Made since the list this engine holds, which is looked at again rather than refused.
    add_mailbox(&s.fake, "mbP", "Projects");
    let message = held(&s.store, 5).unwrap();
    move_to(&s.store, &message, "Projects");

    pass(&mut s).await;
    let mut mailboxes = s
        .fake
        .state
        .lock()
        .unwrap()
        .email(&both)
        .unwrap()
        .mailboxes
        .clone();
    mailboxes.sort();
    assert_eq!(mailboxes, vec!["mbP".to_owned(), "mbW".to_owned()]);
    pass(&mut s).await;
    let mut labels = label_names(&s.store, &held(&s.store, 5).unwrap());
    labels.sort();
    assert_eq!(labels, vec!["Projects".to_owned(), "Work".to_owned()]);
}

#[tokio::test]
async fn moving_to_a_folder_the_server_does_not_have_is_refused_for_good() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let hello = held(&s.store, 1).unwrap();
    // A folder this client has a label for and the server has no mailbox for: listed again
    // before refusing, in case it was made a moment ago, and still not there.
    move_to(&s.store, &hello, "Elsewhere");
    let lists = s.fake.calls("Mailbox/get").len();

    let cancel = CancellationToken::new();
    let report = whole(&mut s.engine, &cancel).await;
    assert!(
        report
            .needs_attention
            .iter()
            .any(|why| why.contains("no mailbox called \"Elsewhere\"")),
        "{report:?}"
    );
    assert_eq!(report.still_queued, 0, "permanent: not kept to retry");
    assert!(s.fake.calls("Mailbox/get").len() > lists, "looked again");
    assert!(
        s.fake
            .calls("Email/set")
            .iter()
            .all(|set| set["update"].as_object().is_none_or(|u| u.is_empty())),
        "nothing was changed"
    );
    assert_eq!(
        s.fake
            .state
            .lock()
            .unwrap()
            .email(&ids[0])
            .unwrap()
            .mailboxes,
        vec!["mbI".to_owned()]
    );
    // Refused, the move is undone here: back in the inbox.
    assert_eq!(
        held(&s.store, 1).map(|m| m.mailbox),
        Some(MailboxRole::Inbox)
    );
}

#[tokio::test]
async fn the_account_s_storage_is_the_tightest_mail_quota_the_server_lists() {
    let mut s = setup().await;
    // None listed: the server keeps no quota, which is no failure.
    assert_eq!(s.engine.quota_jmap().await.unwrap(), None);
    s.fake.state.lock().unwrap().quotas = vec![
        serde_json::json!({
            "id": "q1", "resourceType": "octets", "scope": "account", "name": "mail",
            "types": ["Mail"], "used": 3_000, "hardLimit": 10_000,
        }),
        serde_json::json!({
            "id": "q2", "resourceType": "count", "scope": "account", "name": "messages",
            "types": ["Mail"], "used": 9, "hardLimit": 10,
        }),
    ];
    assert_eq!(
        s.engine.quota_jmap().await.unwrap(),
        Some(mail_proto::Storage {
            used: 3_000,
            limit: 10_000,
        })
    );
    let asked = s.fake.calls("Quota/get").pop().unwrap();
    assert_eq!(asked["ids"], serde_json::Value::Null);
}

#[tokio::test]
async fn a_vacation_reply_is_the_account_s_vacation_response_switched_on_and_off() {
    let mut s = setup().await;
    let away = Vacation {
        account: acct_account(),
        subject: "Away".to_owned(),
        body: "Back on Monday.".to_owned(),
        days: 7,
        addresses: vec![USER.to_owned()],
        from: None,
        during: DateRange {
            from: Some(now()),
            to: None,
        },
    };
    s.engine.set_vacation(Some(&away)).await.unwrap();
    let set = s.fake.state.lock().unwrap().vacation.clone().unwrap();
    assert_eq!(set["isEnabled"], true);
    assert_eq!(set["subject"], "Away");
    assert_eq!(set["textBody"], "Back on Monday.");
    assert_eq!(set["toDate"], serde_json::Value::Null);
    s.engine.set_vacation(None).await.unwrap();
    let set = s.fake.state.lock().unwrap().vacation.clone().unwrap();
    assert_eq!(set["isEnabled"], false);
    assert_eq!(s.fake.calls("VacationResponse/set").len(), 2);
}

/// `subject`, written as a draft and queued to be sent, as pressing send leaves it.
fn queued_send(s: &Setup, identity: IdentityId, subject: &str) -> DraftId {
    let draft = Draft {
        id: DraftId::generate(),
        account: acct_account(),
        identity,
        to: vec![Address::new("ada@example.test".parse().unwrap())],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: subject.to_owned(),
        in_reply_to: None,
        forward_of: None,
        text: "here\r\n".to_owned(),
        html: None,
        attachments: Vec::new(),
        receipt: ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        priority: Priority::Normal,
        delivery: DeliveryReport::Unrequested,
        automatic: false,
        state: SendState::Editing,
        updated: now(),
    };
    s.store
        .apply(
            acct_account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::DraftUpsert(Box::new(draft.clone()))],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();
    let frozen = format!(
        "From: {USER}\r\nTo: ada@example.test\r\nSubject: {subject}\r\n\
         Message-ID: <{subject}@example.test>\r\nDate: Mon, 01 Sep 2026 10:00:00 +0000\r\n\r\nhere\r\n"
    );
    let raw = s.store.blobs().put(frozen.as_bytes()).unwrap();
    s.store
        .enqueue(
            acct_account(),
            RemoteIntent::Send {
                draft: draft.id,
                raw,
                mail_from: USER.to_owned(),
                rcpt_to: vec!["ada@example.test".to_owned()],
                delivery: DeliveryReport::Unrequested,
            },
            &Patch {
                id: ChangeId::generate(),
                changes: vec![],
            },
            now(),
        )
        .unwrap()
        .expect("a submission is always queued");
    s.store
        .set_send_state(draft.id, &SendState::Queued, now())
        .unwrap();
    draft.id
}

/// What a pass did to two queued sends when the server answers a submission with `kind`: the
/// report, the first draft's state, the second's, and the subjects still in the outbox.
async fn refused_sends(kind: &str) -> (SyncReport, SendState, SendState, Vec<String>, usize) {
    let mut s = setup().await;
    pass(&mut s).await;
    let identity = IdentityId::generate();
    mail_store::testing::seed_identity_for(&s.store, identity, acct_account(), USER, Some("Me"));
    let first = queued_send(&s, identity, "first");
    let second = queued_send(&s, identity, "second");
    s.fake.state.lock().unwrap().refuse_submission =
        Some((kind.to_owned(), "the server's reason".to_owned()));
    let cancel = CancellationToken::new();
    let report = whole(&mut s.engine, &cancel).await;
    let waiting = s
        .store
        .outbox_due(
            acct_account(),
            now() + jiff::SignedDuration::from_hours(24 * 365),
        )
        .unwrap()
        .into_iter()
        .filter_map(|entry| match entry.op {
            ProtoOp::Submit { draft, .. } => s.store.draft(draft).ok().map(|d| d.subject),
            _ => None,
        })
        .collect();
    let tried = s.fake.calls("EmailSubmission/set").len();
    (
        report,
        s.store.draft(first).unwrap().state,
        s.store.draft(second).unwrap().state,
        waiting,
        tried,
    )
}

/// A submission the server is unable to take for now keeps its row and says the draft is
/// retrying; the pass hears of the wait, as JMAP's sending shares the account's credential; and
/// the send behind it is not tried.
#[tokio::test]
async fn a_jmap_send_the_server_cannot_take_now_stays_queued_and_holds_back_the_next() {
    let (report, first, second, waiting, tried) = refused_sends("serverFail").await;
    assert_eq!(report.submitted, 0);
    assert_eq!(report.outbox_settled, 0);
    assert!(report.needs_attention.is_empty(), "{report:?}");
    assert!(
        report.verdict.hold.is_some(),
        "the wait is the pass's too: {report:?}"
    );
    assert_eq!(waiting, ["first", "second"], "no row is lost");
    assert_eq!(report.still_queued, 2);
    match first {
        SendState::Failed { retry, .. } => assert!(!matches!(retry, Retry::Fatal), "{retry:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(second, SendState::Queued, "the next did not overtake");
    assert_eq!(tried, 1);
}

/// A submission the server refuses for good is dropped with its reason, said to the person, and
/// the send behind it waits for the next pass.
#[tokio::test]
async fn a_jmap_send_refused_for_good_is_dropped_with_its_reason() {
    let (report, first, second, waiting, tried) = refused_sends("forbiddenFrom").await;
    assert_eq!(report.submitted, 0);
    assert_eq!(report.needs_attention.len(), 1, "{report:?}");
    assert!(report.needs_attention[0].contains("the server's reason"));
    assert_eq!(waiting, ["second"]);
    assert_eq!(report.still_queued, 1);
    match first {
        SendState::Failed { retry, reason } => {
            assert!(matches!(retry, Retry::Fatal), "{retry:?}");
            assert!(reason.contains("the server's reason"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(second, SendState::Queued);
    assert_eq!(tried, 1);
}
