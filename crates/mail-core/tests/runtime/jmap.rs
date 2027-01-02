//! A JMAP account end to end, against the fake in `jmap_fake`: first sync, incremental sync by
//! `Email/changes`, a local flag change drained as `Email/set`, a send through
//! `EmailSubmission`, and a push waking the watch.
//!
//! Real servers are not reachable from a test. What this proves is that the client does what
//! RFC 8620 and RFC 8621 describe, against a server written from the same pages.

use crate::jmap_fake;
use tokio_util::sync::CancellationToken;

use jiff::Timestamp;
use jmap_fake::{Fake, PASSWORD, USER};
use mail_auth::Credential;
use mail_auth::SecretText;
use mail_core::Store;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::pass::Verdict;
use mail_core::runtime::{JmapEngine, Searched, SyncReport, Woke};
use mail_core::sync::{self, report::PassEnd};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::accounts::Configured;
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
    store: Arc<Store>,
    engine: JmapEngine,
    _dir: tempfile::TempDir,
}

fn password(text: &str) -> Arc<mail_auth::Held> {
    Arc::new(mail_auth::Held::new(Credential::Password(SecretText::new(
        text.to_owned(),
    ))))
}

async fn setup() -> Setup {
    let fake = jmap_fake::start().await;
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    let preset = presets::jmap(USER, fake.session_url().parse().unwrap(), HttpAuth::Basic);
    in_write!(store, |write| mail_store::account::put(
        &mut write,
        &mail_store::account::NewAccount {
            id: &acct_account(),
            plan: &preset.plan,
            caps: None,
            at: now(),
        },
    )
    .await
    .unwrap());
    let engine = JmapEngine::new(
        acct_account(),
        preset.plan,
        store.clone(),
        password(PASSWORD),
    )
    .unwrap();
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

/// A whole pass, as the program drives it, with how it ended read back as a report: what was
/// fetched and sent, what was said about it, and what the refusals ask.
async fn whole(engine: &mut JmapEngine, cancel: &CancellationToken) -> SyncReport {
    let preset = presets::jmap(
        USER,
        "https://jmap.example.test/".parse().unwrap(),
        HttpAuth::Basic,
    );
    let account = Configured {
        id: acct_account(),
        address: USER.to_owned(),
        plan: preset.plan,
        caps: preset.expected_caps,
        keep: mail_logic::offline::Keep::Bodies,
        every: mail_logic::offline::Every::default(),
        window: mail_logic::offline::Window::default(),
        remove: mail_logic::offline::Remove::default(),
        junk: mail_logic::junk::Policy::default(),
    };
    match sync::drive(engine, &account, &[all()], cancel, now()).await {
        PassEnd::Finished(end) => {
            let counts = end.counts;
            SyncReport {
                headers_fetched: counts.headers_fetched,
                bodies_fetched: counts.bodies_fetched,
                parts_fetched: counts.parts_fetched,
                outbox_settled: counts.outbox_settled,
                submitted: counts.submitted,
                appended: counts.appended,
                still_queued: counts.still_queued,
                arrived: counts.arrived,
                ruled: counts.ruled,
                verdict: Verdict::of(end.trouble.iter().map(|t| &t.retry)),
                needs_attention: end.trouble.into_iter().filter_map(|t| t.why).collect(),
            }
        }
        PassEnd::Failed { retry, error, .. } => SyncReport {
            needs_attention: vec![error.to_string()],
            verdict: Verdict::of([&retry]),
            ..SyncReport::default()
        },
        PassEnd::Cancelled { .. } => panic!("the pass was cancelled"),
    }
}

/// The message `id`, as the store holds it.
async fn message(store: &Store, id: MessageId) -> Message {
    in_read!(store, |read| mail_core::read::message(&mut read, id)
        .await
        .unwrap()
        .unwrap())
}

/// The conversation `thread`: it, and its messages, oldest first.
async fn conversation(store: &Store, thread: ThreadId) -> (Thread, Vec<Message>) {
    in_read!(store, |read| {
        let thread = mail_core::read::thread(&mut read, thread)
            .await
            .unwrap()
            .unwrap();
        let mut messages = Vec::new();
        for id in &thread.messages {
            messages.extend(mail_core::read::message(&mut read, *id).await.unwrap());
        }
        (thread, messages)
    })
}

/// The seeded message `n`, as the store holds it.
async fn held(store: &Store, n: u32) -> Option<Message> {
    by_message_id(store, &format!("m{n}@example.test")).await
}

/// The message with this `Message-ID`, as the store holds it.
async fn by_message_id(store: &Store, rfc_id: &str) -> Option<Message> {
    let id = in_read!(store, |read| mail_store::message::by_rfc_id(
        &mut read,
        &acct_account(),
        &mail_domain::RfcMessageId::parse(rfc_id).unwrap(),
    )
    .await
    .unwrap())?;
    Some(message(store, id).await)
}

/// How many conversations the store holds, of every account.
async fn held_count(store: &Store) -> u64 {
    let everywhere = mail_store::thread::Scope {
        account: None,
        place: mail_store::thread::Place::Everywhere,
    };
    in_read!(store, |read| mail_store::filter::count(
        &mut read,
        &Filter::All,
        &everywhere,
        now()
    )
    .await
    .unwrap())
}

/// `patch`, written.
async fn apply(store: &Store, patch: &Patch) {
    in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &acct_account(),
        patch,
        jiff::Timestamp::now()
    )
    .await
    .unwrap());
}

/// `intent`, queued with `undo` to put back what it changed.
async fn enqueue(store: &Store, intent: RemoteIntent, undo: &Patch) -> Option<OutboxId> {
    in_write!(store, |write| mail_core::write::enqueue(
        &mut write,
        &acct_account(),
        intent,
        undo,
        None,
        now()
    )
    .await
    .unwrap())
}

/// The blob of `bytes`, stored.
async fn blob(store: &Store, bytes: &[u8]) -> BlobHash {
    in_write!(store, |write| mail_store::blob::put(&mut write, bytes)
        .await
        .unwrap())
}

/// No changes: the undo of work that changed nothing here.
fn nothing() -> Patch {
    Patch {
        id: ChangeId::generate(),
        changes: vec![],
    }
}

async fn label_names(store: &Store, message: &Message) -> Vec<String> {
    let known = in_read!(store, |read| mail_store::label::list(
        &mut read,
        &message.account
    )
    .await
    .unwrap());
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
    assert!(held(&s.store, 4).await.is_none());

    let hello = held(&s.store, 1).await.unwrap();
    assert_eq!(hello.mailbox, MailboxRole::Inbox);
    assert_eq!(
        (hello.read, hello.star),
        (ReadState::Unread, Star::Unstarred)
    );
    // The body is the message's own text, from the downloaded RFC 5322 bytes.
    assert!(matches!(&hello.body, Body::Present { text: Some(t), .. } if t.contains("pelicans")));
    let lunch = held(&s.store, 2).await.unwrap();
    assert_eq!((lunch.read, lunch.star), (ReadState::Read, Star::Starred));
    let report_ = held(&s.store, 3).await.unwrap();
    assert_eq!(report_.mailbox, MailboxRole::Archive);
    assert_eq!(
        label_names(&s.store, &report_).await,
        vec!["Work".to_owned()]
    );

    // The mailboxes became folders, the roles capabilities, and push was noticed.
    let folders = in_read!(s.store, |read| mail_store::folder::list(
        &mut read,
        &acct_account()
    )
    .await
    .unwrap());
    assert!(folders.iter().any(|f| f.folder.path == "Work"));
    assert!(s.engine.pushes());
    // Paged listing (the fake pages by two) and chunked gets (two per get) both happened.
    assert!(s.fake.calls("Email/query").len() >= 2);
    assert!(
        s.fake
            .calls("Email/get")
            .iter()
            .all(|a| a["ids"].as_array().is_none_or(|ids| ids.len() <= 2))
    );
    let cursor = in_read!(s.store, |read| mail_store::sync::cursor(&mut read, &all())
        .await
        .unwrap());
    assert_eq!(
        cursor,
        Some(SyncCursor::Jmap {
            email_state: s.fake.state.lock().unwrap().email_state(),
            mailbox_state: "m1".to_owned()
        })
    );
}

/// Mail older than the account keeps by itself comes as headers alone, and opening it brings the
/// rest.
#[tokio::test]
async fn mail_older_than_the_window_is_fetched_when_it_is_opened() {
    let mut s = setup().await;
    seed(&s.fake);
    s.engine = s.engine.downloading_since(Some(now()));
    let report = pass(&mut s).await;
    assert_eq!((report.headers_fetched, report.bodies_fetched), (3, 0));
    let hello = held(&s.store, 1).await.unwrap();
    assert!(!matches!(hello.body, Body::Present { .. }), "{hello:?}");

    s.engine
        .fetch_body(hello.id, &CancellationToken::new(), now())
        .await
        .unwrap();
    let hello = held(&s.store, 1).await.unwrap();
    assert!(matches!(&hello.body, Body::Present { text: Some(t), .. } if t.contains("pelicans")));
}

#[tokio::test]
async fn what_a_rule_does_to_arrivals_leaves_in_the_same_pass() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    in_write!(s.store, |write| mail_store::rule::put(
        &mut write,
        &Rule {
            id: RuleId::generate(),
            account: acct_account(),
            name: "Everything from Ada is junk".to_owned(),
            position: 1,
            state: RuleState::Enabled,
            filter: Filter::From(TextMatch::Contains("ada@example.test".to_owned())),
            actions: vec![RuleAction::Spam],
            after: AfterMatch::Continue,
            made: now() - jiff::SignedDuration::from_hours(24 * 30),
            reply_days: 4,
        }
    )
    .await
    .unwrap());
    let report = pass(&mut s).await;
    assert_eq!(
        report.arrived.len(),
        3,
        "told of every email the pass stored"
    );
    assert_eq!(report.outbox_settled, 2, "the moves left in the same pass");
    for (n, id) in [(1, &ids[0]), (2, &ids[1])] {
        assert_eq!(held(&s.store, n).await.unwrap().mailbox, MailboxRole::Spam);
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
async fn a_listing_whose_results_change_between_pages_starts_again() {
    let mut s = setup().await;
    seed(&s.fake);
    s.fake.state.lock().unwrap().vanish_mid_listing = true;
    // Three followed emails in pages of two, and the newest goes before the second page: by
    // position, the oldest would be passed over.
    let report = pass(&mut s).await;
    assert_eq!(report.headers_fetched, 2);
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
    assert_eq!(held(&s.store, 1).await.unwrap().read, ReadState::Read);
    assert_eq!(
        held(&s.store, 2).await.unwrap().mailbox,
        MailboxRole::Archive
    );
    assert!(held(&s.store, 3).await.is_none());
    assert_eq!(held(&s.store, 5).await.unwrap().mailbox, MailboxRole::Inbox);
    // `Email/changes` answered it; the only query was the count, which lists no ids.
    assert!(!s.fake.calls("Email/changes").is_empty());
    assert_eq!(listings(&s.fake), listings_before);
}

/// Queries that listed ids, as opposed to asking for the count alone.
fn listings(fake: &Fake) -> usize {
    fake.calls("Email/query")
        .iter()
        // A listing of drafts asks for a keyword, and is made on every pass.
        .filter(|a| a["limit"].as_u64() != Some(0) && a["filter"].get("hasKeyword").is_none())
        .count()
}

#[tokio::test]
async fn a_flag_changed_here_reaches_the_server_as_a_patch() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let hello = held(&s.store, 1).await.unwrap();
    apply(
        &s.store,
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::MessageStar(hello.id, Star::Starred)],
        },
    )
    .await;
    enqueue(
        &s.store,
        RemoteIntent::SetFlags {
            messages: vec![hello.id],
            read: None,
            star: Some(Star::Starred),
        },
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::MessageStar(hello.id, Star::Unstarred)],
        },
    )
    .await;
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
    assert_eq!(held(&s.store, 1).await.unwrap().star, Star::Starred);
}

/// A label made here is a mailbox there from the first conversation that wears it, with those
/// above it made first.
#[tokio::test]
async fn a_label_made_here_is_made_on_the_server_when_something_wears_it() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let hello = held(&s.store, 1).await.unwrap();
    let label = in_write!(s.store, |write| mail_store::label::create(
        &mut write,
        &acct_account(),
        "Trips/Lisbon"
    )
    .await
    .unwrap());
    let (thread, _) = conversation(&s.store, hello.thread).await;
    let caps = presets::jmap(
        USER,
        "https://unused.example".parse().unwrap(),
        HttpAuth::Basic,
    )
    .expected_caps;
    let applied = Op::Label(label, Membership::In).apply(
        &Target::Threads(vec![hello.thread]),
        &thread,
        std::slice::from_ref(&hello),
        &caps,
        now(),
    );
    apply(&s.store, &applied.forward).await;
    let intent = applied.remote.expect("a label the server is told of");
    enqueue(&s.store, intent, &applied.inverse).await;

    let report = pass(&mut s).await;
    assert_eq!(report.outbox_settled, 1);
    let (parent, made, worn) = {
        let state = s.fake.state.lock().unwrap();
        let find = |name: &str| {
            state
                .mailboxes
                .iter()
                .find(|(_, n, ..)| n == name)
                .cloned()
                .unwrap()
        };
        let worn = state.email(&ids[0]).unwrap().mailboxes.clone();
        (find("Trips"), find("Lisbon"), worn)
    };
    assert_eq!(made.2.as_ref(), Some(&parent.0));
    assert!(worn.contains(&made.0) && !worn.contains(&parent.0));
    pass(&mut s).await;
    let hello = held(&s.store, 1).await.unwrap();
    assert_eq!(label_names(&s.store, &hello).await, ["Trips/Lisbon"]);
}

/// Archiving on a server with no Archive makes one: an email must be in some mailbox, so taking
/// it out of the inbox alone would be refused and undone.
#[tokio::test]
async fn archiving_makes_the_archive_a_server_has_not_got() {
    use mail_domain::ArchiveMeans;
    let mut s = setup().await;
    let ids = seed(&s.fake);
    s.fake
        .state
        .lock()
        .unwrap()
        .mailboxes
        .retain(|(_, name, ..)| name != "Archive");
    pass(&mut s).await;
    let hello = held(&s.store, 1).await.unwrap();
    let (thread, _) = conversation(&s.store, hello.thread).await;
    let account = mail_store::account::get(&mut s.store.read().await.unwrap(), &acct_account())
        .await
        .unwrap()
        .unwrap();
    let caps = account
        .caps
        .expect("the first pass said what the server can do");
    assert_eq!(caps.archive, ArchiveMeans::DropInbox);
    let applied = Op::Archive.apply(
        &Target::Threads(vec![hello.thread]),
        &thread,
        std::slice::from_ref(&hello),
        &caps,
        now(),
    );
    apply(&s.store, &applied.forward).await;
    let intent = applied.remote.expect("an archive the server is told of");
    enqueue(&s.store, intent, &applied.inverse).await;

    assert_eq!(pass(&mut s).await.outbox_settled, 1);
    let (made, worn) = {
        let state = s.fake.state.lock().unwrap();
        let made = state
            .mailboxes
            .iter()
            .find(|(.., role)| role.as_deref() == Some("archive"))
            .cloned()
            .expect("an Archive was made");
        (made, state.email(&ids[0]).unwrap().mailboxes.clone())
    };
    assert_eq!(made.1, "Archive");
    assert_eq!(worn, [made.0]);
}

/// A copy within one account is the same email in one more mailbox: the target added to its
/// `mailboxIds` by a patch, the inbox left, and still one message here after the next sync.
#[tokio::test]
async fn a_copy_to_a_folder_adds_the_mailbox_and_keeps_the_rest() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let hello = held(&s.store, 1).await.unwrap();
    let work = in_read!(s.store, |read| mail_store::label::list(
        &mut read,
        &acct_account()
    )
    .await
    .unwrap())
    .into_iter()
    .find(|l| l.name == "Work")
    .expect("the Work mailbox, as a label")
    .id;
    let (thread, _) = conversation(&s.store, hello.thread).await;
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
    apply(&s.store, &applied.forward).await;
    enqueue(
        &s.store,
        applied.remote.expect("a copy the server is told of"),
        &applied.inverse,
    )
    .await;
    let held_before = held_count(&s.store).await;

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
    assert_eq!(held_count(&s.store).await, held_before);
    let hello = held(&s.store, 1).await.unwrap();
    assert_eq!(hello.mailbox, MailboxRole::Inbox);
    assert_eq!(label_names(&s.store, &hello).await, ["Work"]);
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
    let raw = blob(&s.store, frozen.as_bytes()).await;
    enqueue(
        &s.store,
        RemoteIntent::Send {
            draft: DraftId::generate(),
            raw,
            mail_from: USER.to_owned(),
            rcpt_to: vec![
                "ada@example.test".to_owned(),
                "blind@example.test".to_owned(),
            ],
            delivery: mail_domain::DeliveryReport::Unrequested,
        },
        &nothing(),
    )
    .await;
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
        by_message_id(&s.store, "sent1@example.test")
            .await
            .map(|m| m.mailbox),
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
    assert!(held(&s.store, 6).await.is_some());
}

#[tokio::test]
async fn a_refused_password_stops_the_pass_and_says_so() {
    let mut s = setup().await;
    let plan = presets::jmap(USER, s.fake.session_url().parse().unwrap(), HttpAuth::Basic).plan;
    s.engine = JmapEngine::new(acct_account(), plan, s.store.clone(), password("wrong")).unwrap();
    let cancel = CancellationToken::new();
    let report = whole(&mut s.engine, &cancel).await;
    assert!(report.verdict.reauth, "{report:?}");
}

/// "Delete forever" as the window does it: the deletion queued while the store still knows the
/// email's id, then the message removed here.
async fn delete_forever(store: &Store, message: &Message) {
    let (thread, messages) = conversation(store, message.thread).await;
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
    enqueue(store, applied.remote.expect("in Trash"), &applied.inverse)
        .await
        .expect("queued");
    apply(store, &applied.forward).await;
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
    let message = held(&s.store, 5).await.expect("synced into Trash");
    assert_eq!(message.mailbox, MailboxRole::Trash);

    delete_forever(&s.store, &message).await;
    assert!(held(&s.store, 5).await.is_none(), "gone here at once");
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
    assert!(held(&s.store, 5).await.is_none());
    let addresses = in_read!(s.store, |read| mail_store::remote::held_in(
        &mut read,
        &all()
    )
    .await
    .unwrap());
    assert!(!addresses.contains(&RemoteRef::Jmap {
        email_id: trashed.into()
    }));
}

#[tokio::test]
async fn a_sent_message_left_in_sent_beside_the_trash_can_still_be_deleted_for_good() {
    let mut s = setup().await;
    let trashed = s.fake.state.lock().unwrap().deliver(
        &raw(7, "Sent and binned", "gone"),
        &["mbS", "mbT"],
        &["$seen"],
        "2026-09-01T09:07:00Z",
    );
    pass(&mut s).await;
    let message = held(&s.store, 7).await.expect("synced into Trash");
    assert_eq!(message.mailbox, MailboxRole::Trash);

    delete_forever(&s.store, &message).await;
    pass(&mut s).await;
    assert!(s.fake.state.lock().unwrap().email(&trashed).is_none());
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
    let message = held(&s.store, 6).await.expect("synced into Trash");
    delete_forever(&s.store, &message).await;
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
        held(&s.store, 6).await.map(|m| m.mailbox),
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
    let lunch = held(&s.store, 2).await.unwrap();
    assert_eq!(lunch.body, Body::Absent, "a search fetches no body");
    assert_eq!((lunch.read, lunch.star), (ReadState::Read, Star::Starred));
    assert!(held(&s.store, 5).await.is_some());
    assert!(
        held(&s.store, 1).await.is_none(),
        "what did not match is not fetched"
    );
    let mut threads = Vec::new();
    for n in [2, 5] {
        threads.push(held(&s.store, n).await.unwrap().thread);
    }
    let found = in_read!(s.store, |read| mail_store::message::found_in(
        &mut read, &threads
    )
    .await
    .unwrap());
    assert_eq!(found, threads);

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
    assert_eq!(held_count(&s.store).await, 2);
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

/// The draft `id` of `identity`, as it is being written, with `body` for its text.
async fn write_draft(store: &Store, id: DraftId, identity: IdentityId, body: &str) {
    let draft = Draft {
        id,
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
        original: None,
        automatic: false,
        state: SendState::Editing,
        updated: now(),
    };
    apply(
        store,
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftUpsert(Box::new(draft))],
        },
    )
    .await;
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
    let identity = seed::add_identity(
        &s.store,
        &acct_account(),
        "me@example.test",
        IsDefault::Default,
    )
    .await;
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
        write_draft(&s.store, draft, identity, body).await;
        enqueue(
            &s.store,
            RemoteIntent::KeepDraft {
                draft,
                mailbox: drafts.clone(),
                message_id: message_id.clone(),
            },
            &nothing(),
        )
        .await;
        pass(&mut s).await;
    }
    let kept = copies(&s.fake);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let (mailboxes, keywords, raw) = &kept[0];
    assert_eq!(mailboxes, &vec!["mbD".to_owned()]);
    assert!(keywords.contains(&"$draft".to_owned()), "{keywords:?}");
    assert!(raw.contains("second thoughts"), "{raw}");
    // Nothing of it is kept here as a message: the draft is the document.
    assert!(by_message_id(&s.store, &message_id).await.is_none());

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
    enqueue(
        &s.store,
        RemoteIntent::DropDraft {
            draft,
            mailbox: drafts,
            message_id: message_id.clone(),
        },
        &nothing(),
    )
    .await;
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
async fn move_to(store: &Store, message: &Message, folder: &str) {
    let (thread, messages) = conversation(store, message.thread).await;
    let (caps, labels) = in_read!(store, |read| (
        mail_store::account::caps(&mut read, &acct_account())
            .await
            .unwrap()
            .expect("synced"),
        mail_store::label::list(&mut read, &acct_account())
            .await
            .unwrap()
    ));
    // The folder's label, made the first time it is filed into, as the window's Move to… does.
    let label = match labels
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
            apply(
                store,
                &Patch {
                    id: ChangeId::generate(),
                    changes: vec![Change::LabelUpsert(label.clone())],
                },
            )
            .await;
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
    enqueue(
        store,
        applied.remote.expect("filing is said to the server"),
        &applied.inverse,
    )
    .await
    .expect("queued");
    apply(store, &applied.forward).await;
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
    let hello = held(&s.store, 1).await.unwrap();
    move_to(&s.store, &hello, "Projects").await;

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
    let hello = held(&s.store, 1).await.unwrap();
    assert_eq!(hello.mailbox, MailboxRole::Archive);
    assert_eq!(
        label_names(&s.store, &hello).await,
        vec!["Projects".to_owned()]
    );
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
    let message = held(&s.store, 5).await.unwrap();
    move_to(&s.store, &message, "Projects").await;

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
    let mut labels = label_names(&s.store, &held(&s.store, 5).await.unwrap()).await;
    labels.sort();
    assert_eq!(labels, vec!["Projects".to_owned(), "Work".to_owned()]);
}

#[tokio::test]
async fn moving_to_a_folder_the_server_does_not_have_is_refused_for_good() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let hello = held(&s.store, 1).await.unwrap();
    // A folder this client has a label for and the server has no mailbox for: listed again
    // before refusing, in case it was made a moment ago, and still not there.
    move_to(&s.store, &hello, "Elsewhere").await;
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
        held(&s.store, 1).await.map(|m| m.mailbox),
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
async fn queued_send(s: &Setup, identity: IdentityId, subject: &str) -> DraftId {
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
        original: None,
        automatic: false,
        state: SendState::Editing,
        updated: now(),
    };
    apply(
        &s.store,
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftUpsert(Box::new(draft.clone()))],
        },
    )
    .await;
    let frozen = format!(
        "From: {USER}\r\nTo: ada@example.test\r\nSubject: {subject}\r\n\
         Message-ID: <{subject}@example.test>\r\nDate: Mon, 01 Sep 2026 10:00:00 +0000\r\n\r\nhere\r\n"
    );
    let raw = blob(&s.store, frozen.as_bytes()).await;
    enqueue(
        &s.store,
        RemoteIntent::Send {
            draft: draft.id,
            raw,
            mail_from: USER.to_owned(),
            rcpt_to: vec!["ada@example.test".to_owned()],
            delivery: DeliveryReport::Unrequested,
        },
        &nothing(),
    )
    .await
    .expect("a submission is always queued");
    in_write!(s.store, |write| mail_store::draft::set_state(
        &mut write,
        draft.id,
        &SendState::Queued,
        now()
    )
    .await
    .unwrap());
    draft.id
}

/// The draft `id`, if there is one.
async fn draft_of(store: &Store, id: DraftId) -> Option<Draft> {
    in_read!(store, |read| mail_core::read::draft(&mut read, id)
        .await
        .unwrap())
}

/// What a pass did to two queued sends when the server answers a submission with `kind`: the
/// report, the first draft's state, the second's, and the subjects still in the outbox.
async fn refused_sends(kind: &str) -> (SyncReport, SendState, SendState, Vec<String>, usize) {
    let mut s = setup().await;
    pass(&mut s).await;
    let me = Identity {
        from: Address {
            name: Some("Me".to_owned()),
            ..seed::person(USER)
        },
        ..seed::identity(&acct_account(), USER, IsDefault::Default)
    };
    let identity = me.id;
    in_write!(s.store, |write| mail_store::account::insert_identity(
        &mut write, &me
    )
    .await
    .unwrap());
    let first = queued_send(&s, identity, "first").await;
    let second = queued_send(&s, identity, "second").await;
    s.fake.state.lock().unwrap().refuse_submission =
        Some((kind.to_owned(), "the server's reason".to_owned()));
    let cancel = CancellationToken::new();
    let report = whole(&mut s.engine, &cancel).await;
    let due = in_read!(s.store, |read| mail_store::outbox::due(
        &mut read,
        &acct_account(),
        now() + jiff::SignedDuration::from_hours(24 * 365)
    )
    .await
    .unwrap());
    let mut waiting = Vec::new();
    for entry in due {
        if let ProtoOp::Submit { draft, .. } = entry.op {
            waiting.extend(draft_of(&s.store, draft).await.map(|d| d.subject));
        }
    }
    let tried = s.fake.calls("EmailSubmission/set").len();
    (
        report,
        draft_of(&s.store, first).await.unwrap().state,
        draft_of(&s.store, second).await.unwrap().state,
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

/// The change is refused for one email of two: the other has it on the server, and keeps it here.
#[tokio::test]
async fn a_change_refused_for_one_email_is_undone_for_that_one_alone() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    let took = held(&s.store, 1).await.unwrap();
    let refused = held(&s.store, 2).await.unwrap();
    s.fake.state.lock().unwrap().refuse_update = Some(ids[1].clone());
    let both = |star| Patch {
        id: ChangeId::generate(),
        changes: vec![
            Change::MessageStar(took.id, star),
            Change::MessageStar(refused.id, star),
        ],
    };
    apply(&s.store, &both(Star::Starred)).await;
    enqueue(
        &s.store,
        RemoteIntent::SetFlags {
            messages: vec![took.id, refused.id],
            read: None,
            star: Some(Star::Starred),
        },
        &both(Star::Unstarred),
    )
    .await;
    whole(&mut s.engine, &CancellationToken::new()).await;
    assert_eq!(held(&s.store, 1).await.unwrap().star, Star::Starred);
    assert_eq!(held(&s.store, 2).await.unwrap().star, Star::Unstarred);
}

/// The server forgot the state this client last synced to: what changed meanwhile on a message
/// already held is still learned.
#[tokio::test]
async fn a_state_the_server_forgot_still_brings_the_flags_changed_since() {
    let mut s = setup().await;
    let ids = seed(&s.fake);
    pass(&mut s).await;
    assert_eq!(held(&s.store, 1).await.unwrap().read, ReadState::Unread);
    {
        let mut state = s.fake.state.lock().unwrap();
        state.touch(&ids[0], |e| e.keywords.push("$seen".to_owned()));
        state.oldest = state.state;
    }
    pass(&mut s).await;
    assert_eq!(held(&s.store, 1).await.unwrap().read, ReadState::Read);
}

/// Changes answered a few at a time are all followed in one pass.
#[tokio::test]
async fn changes_that_come_in_several_pages_all_arrive_in_one_pass() {
    let mut s = setup().await;
    seed(&s.fake);
    pass(&mut s).await;
    {
        let mut state = s.fake.state.lock().unwrap();
        state.changes_per_call = Some(1);
        for n in 10..15 {
            state.deliver(
                &raw(n, "More", "about herons"),
                &["mbI"],
                &[],
                "2026-09-02T09:00:00Z",
            );
        }
    }
    let report = pass(&mut s).await;
    assert_eq!((report.headers_fetched, report.bodies_fetched), (5, 5));
    assert_eq!(s.fake.calls("Email/changes").len(), 5);
}

/// A source of tokens that has one more to give after the first is refused.
struct Renewing {
    renewed: std::sync::atomic::AtomicUsize,
    /// Whether the token it renews to is one the server takes.
    good: bool,
}

type TokenAnswer<'a, T> =
    std::pin::Pin<Box<dyn Future<Output = Result<T, mail_auth::CredentialError>> + Send + 'a>>;

impl mail_auth::TokenSource for Renewing {
    fn ahead<'a>(&'a self, _: mail_auth::Token) -> TokenAnswer<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn after_refusal<'a>(
        &'a self,
        _: mail_auth::Token,
    ) -> TokenAnswer<'a, mail_auth::AfterRefusal> {
        Box::pin(async {
            self.renewed
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(mail_auth::AfterRefusal::TryAgain)
        })
    }

    fn current<'a>(&'a self, _: mail_auth::Token) -> TokenAnswer<'a, Credential> {
        Box::pin(async {
            let renewed = self.renewed.load(std::sync::atomic::Ordering::SeqCst);
            let token = match (renewed, self.good) {
                (0, _) => "first",
                (_, true) => "second",
                (_, false) => "wrong",
            };
            Ok(Credential::Bearer(SecretText::new(token.to_owned())))
        })
    }
}

async fn signed_in_by(s: &mut Setup, good: bool) -> Arc<Renewing> {
    let tokens = Arc::new(Renewing {
        renewed: 0.into(),
        good,
    });
    s.fake.state.lock().unwrap().token = Some("first".to_owned());
    let plan = presets::jmap(
        USER,
        s.fake.session_url().parse().unwrap(),
        HttpAuth::Bearer,
    )
    .plan;
    s.engine = JmapEngine::new(acct_account(), plan, s.store.clone(), tokens.clone()).unwrap();
    tokens
}

/// A token refused between two requests is renewed once, and the pass does not notice.
#[tokio::test]
async fn a_token_refused_part_way_is_renewed_once_and_the_pass_goes_on() {
    let mut s = setup().await;
    seed(&s.fake);
    let tokens = signed_in_by(&mut s, true).await;
    s.engine.connect().await.unwrap();
    s.fake.state.lock().unwrap().token = Some("second".to_owned());
    pass(&mut s).await;
    assert!(held(&s.store, 1).await.is_some());
    assert_eq!(tokens.renewed.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// A server that refuses the renewed token too does not send the person to sign in again.
#[tokio::test]
async fn a_renewed_token_refused_as_well_does_not_ask_for_a_sign_in() {
    let mut s = setup().await;
    let _tokens = signed_in_by(&mut s, false).await;
    s.engine.connect().await.unwrap();
    s.fake.state.lock().unwrap().token = Some("second".to_owned());
    let report = whole(&mut s.engine, &CancellationToken::new()).await;
    assert!(!report.verdict.reauth, "{report:?}");
    assert!(!report.needs_attention.is_empty());
}

/// `serverPartialFail` on the submission may mean the message went: it is not sent again by
/// itself, and the draft says it may have been sent.
#[tokio::test]
async fn a_jmap_send_answered_as_partly_done_is_not_sent_again() {
    let mut s = setup().await;
    pass(&mut s).await;
    let me = Identity {
        from: Address {
            name: Some("Me".to_owned()),
            ..seed::person(USER)
        },
        ..seed::identity(&acct_account(), USER, IsDefault::Default)
    };
    let identity = me.id;
    in_write!(s.store, |write| mail_store::account::insert_identity(
        &mut write, &me
    )
    .await
    .unwrap());
    let draft = queued_send(&s, identity, "once").await;
    s.fake.state.lock().unwrap().partly_fail_submission = true;
    let cancel = CancellationToken::new();

    whole(&mut s.engine, &cancel).await;
    s.fake.state.lock().unwrap().partly_fail_submission = false;
    let report = whole(&mut s.engine, &cancel).await;

    assert_eq!(report.submitted, 0, "{report:?}");
    assert_eq!(s.fake.calls("EmailSubmission/set").len(), 1);
    let state = draft_of(&s.store, draft).await.unwrap().state;
    assert!(
        matches!(
            &state,
            SendState::Failed {
                retry: Retry::Unanswered,
                ..
            }
        ),
        "{state:?}"
    );
}

/// A token is tried as the account is added, as a password is: a wrong one is said then, and
/// leaves no account behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_jmap_account_is_added_only_with_a_token_its_server_takes() {
    let fake = jmap_fake::start().await;
    fake.state.lock().unwrap().token = Some("right".to_owned());
    let (_dir, store) = seed::open().await;
    let store = Arc::new(store);
    let secrets = mail_auth::Vault::in_memory();
    let setup = mail_logic::account::Setup::Jmap {
        session: Some(fake.session_url()),
        login: None,
        auth: HttpAuth::Basic,
    };
    let add = async |token: &str| {
        mail_core::Mail::new(store.clone(), tokio::runtime::Handle::current())
            .with_vault(secrets.clone())
            .with_environment(mail_core::Environment {
                jmap_token: Some(token.to_owned()),
                ..Default::default()
            })
            .accounts()
            .add(
                mail_core::account::Requested {
                    address: USER,
                    manual: Some(&setup),
                    microsoft: false,
                    graph: false,
                    receive: mail_core::account::Receive::Usual,
                },
                &|_| {},
            )
            .await
    };
    let held = async || {
        in_read!(store, |read| mail_store::account::by_address(
            &mut read, USER
        )
        .await
        .unwrap())
        .is_some()
    };

    add("wrong").await.expect_err("the server refuses it");
    assert!(!held().await);
    add("right").await.expect("the server takes it");
    assert!(held().await);
}
