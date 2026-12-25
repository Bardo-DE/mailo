//! `mailo unsubscribe`: what a list message offers, and the `mailto:` way out.
//!
//! The one-click `POST` is covered in `mail-core/tests/runtime/unsubscribe.rs` against a local TLS
//! listener. What is left to prove here is the half that touches the store: the headers are
//! read from the raw message, a `mailto:` becomes a queued message from the right address, and
//! a web page is printed rather than fetched. No test here reaches the network: the only paths
//! that could are the one-click ones, and no fixture below offers one-click to the CLI.

use crate::store::acct_account;
use jiff::Timestamp;
use mail_app::cli::{self as cli, Command, UnsubscribeStep};
use mail_core::Store;
use mail_domain::*;
use std::sync::Arc;

fn at(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
}

async fn exercise(store: &Arc<Store>, command: &Command) -> Result<String, String> {
    cli::run(&crate::cli_mail::mail_at(store, at(100)), command).await
}

/// An account with two identities: the default, and an alias the list mail is addressed to,
/// whose id comes back with the store.
async fn seeded() -> (Arc<Store>, tempfile::TempDir, IdentityId) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    let mut plan = mail_domain::presets::manual_pop3(
        "me@example.test",
        &mail_domain::presets::ManualPop3 {
            pop3: mail_domain::Endpoint {
                host: "pop.example.test".to_owned(),
                port: 995,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: "smtp.example.test".to_owned(),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        },
    )
    .plan;
    plan.address = "me@example.test".to_owned();
    mail_core::fixtures::seed::add_planned(&store, &acct_account(), &plan, None).await;
    mail_core::fixtures::seed::folders(&store, &acct_account(), &["INBOX"]).await;
    mail_core::fixtures::seed::add_identity(
        &store,
        &acct_account(),
        "me@example.test",
        IsDefault::Default,
    )
    .await;
    let alias = mail_core::fixtures::seed::add_identity(
        &store,
        &acct_account(),
        "lists@example.test",
        IsDefault::Alternate,
    )
    .await;
    (Arc::new(store), dir, alias)
}

/// Store a message with these list headers, addressed to the alias, in `thread` or a new one.
/// Returns its id and thread.
async fn list_message(
    store: &Store,
    n: i64,
    headers: &str,
    thread: Option<ThreadId>,
    body: Presence,
) -> (MessageId, ThreadId) {
    let rfc_id = format!("list{n}@example.test");
    let raw_bytes = format!(
        "From: news@example.test\r\nTo: lists@example.test\r\nSubject: news {n}\r\n\
         Message-ID: <{rfc_id}>\r\n{headers}\r\nthis week's news\r\n"
    );
    let raw = mail_core::fixtures::seed::put_blob(store, raw_bytes.as_bytes()).await;
    let id = MessageId::generate();
    let message = Message {
        id,
        thread: thread.unwrap_or_else(ThreadId::generate),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&rfc_id).unwrap()),
        date: at(n),
        from: Some(Address {
            name: Some("News".to_owned()),
            email: "news@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![Address {
            name: None,
            email: "lists@example.test".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: format!("news {n}"),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&rfc_id),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: match body {
            Presence::Fetched => Body::Present {
                text: Some("this week's news".to_owned()),
                raw,
            },
            Presence::HeadersOnly => Body::Absent,
        },
        attachments: vec![],
    };
    mail_core::write::ingest(
        store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: vec![Fetched {
                remote: RemoteRef::Pop {
                    uidl: format!("u{n}"),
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
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let thread =
        mail_core::fixtures::in_read!(store, |read| mail_core::read::message(&mut read, id)
            .await
            .unwrap()
            .expect("the message was ingested")
            .thread);
    (id, thread)
}

/// Every draft of the account.
async fn drafts(store: &Store) -> Vec<Draft> {
    mail_core::fixtures::in_read!(store, |read| mail_core::read::drafts(
        &mut read,
        &acct_account()
    )
    .await
    .unwrap())
}

/// What is queued for the account.
async fn queued(store: &Store) -> Vec<ProtoOp> {
    mail_core::fixtures::seed::outbox_ops(store, &acct_account()).await
}

#[derive(Clone, Copy)]
enum Presence {
    Fetched,
    HeadersOnly,
}

const MAILTO: &str = "List-Id: Weekly News <news.example.test>\r\n\
    List-Unsubscribe: <https://example.test/page>, \
    <mailto:leave@example.test?subject=remove%20me&body=unsubscribe%20lists>\r\n";

fn unsubscribe(target: uuid::Uuid, step: UnsubscribeStep) -> Command {
    Command::Unsubscribe { target, step }
}

#[tokio::test]
async fn show_lists_every_way_out_and_marks_the_one_it_would_take() {
    let (store, _dir, _alias) = seeded().await;
    let (message, _) = list_message(&store, 1, MAILTO, None, Presence::Fetched).await;

    let out = exercise(
        &store,
        &unsubscribe(*message.as_uuid(), UnsubscribeStep::Show),
    )
    .await
    .unwrap();
    assert!(out.contains("Weekly News <news.example.test>"), "{out}");
    assert!(
        out.contains("  web page   https://example.test/page (shown, not opened)"),
        "{out}"
    );
    assert!(
        out.contains("* mail       to leave@example.test, subject \"remove me\""),
        "{out}"
    );
    // Showing does nothing.
    assert!(drafts(&store).await.is_empty());
    assert!(queued(&store).await.is_empty());
}

#[tokio::test]
async fn a_mailto_becomes_a_queued_message_from_the_address_the_list_writes_to() {
    let (store, _dir, alias) = seeded().await;
    let (_, thread) = list_message(&store, 1, MAILTO, None, Presence::Fetched).await;

    let out = exercise(
        &store,
        &unsubscribe(*thread.as_uuid(), UnsubscribeStep::Act),
    )
    .await
    .unwrap();
    assert!(out.contains("queued an unsubscribe message"), "{out}");

    let drafts = drafts(&store).await;
    assert_eq!(drafts.len(), 1, "{drafts:?}");
    let draft = &drafts[0];
    // The alias the list mail came to, not the account's default.
    assert_eq!(draft.identity, alias);
    assert_eq!(
        draft.to,
        vec![Address {
            name: None,
            email: "leave@example.test".parse().unwrap()
        }]
    );
    assert!(draft.cc.is_empty() && draft.bcc.is_empty());
    assert_eq!(draft.subject, "remove me");
    // Exactly the URI's body: no signature appended to what list software may read as commands.
    assert_eq!(draft.text, "unsubscribe lists");
    assert_eq!(draft.state, SendState::Queued);

    let due = queued(&store).await;
    assert_eq!(due.len(), 1, "nothing was queued");
    let ProtoOp::Submit {
        mail_from,
        rcpt_to,
        raw,
        ..
    } = &due[0]
    else {
        panic!("expected a submission, got {:?}", due[0]);
    };
    assert_eq!(mail_from, "lists@example.test");
    assert_eq!(rcpt_to, &vec!["leave@example.test".to_owned()]);
    let bytes = mail_core::fixtures::seed::blob_bytes(&store, raw).await;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("Subject: remove me"), "{text}");
}

#[tokio::test]
async fn a_mailto_with_no_subject_says_unsubscribe() {
    let (store, _dir, _alias) = seeded().await;
    let (message, _) = list_message(
        &store,
        1,
        "List-Unsubscribe: <mailto:leave@example.test>\r\n",
        None,
        Presence::Fetched,
    )
    .await;
    exercise(
        &store,
        &unsubscribe(*message.as_uuid(), UnsubscribeStep::Act),
    )
    .await
    .unwrap();
    let drafts = drafts(&store).await;
    assert_eq!(drafts[0].subject, "unsubscribe");
    assert_eq!(drafts[0].text, "");
}

#[tokio::test]
async fn a_thread_uses_its_newest_message_that_offers_a_way_out() {
    let (store, _dir, _alias) = seeded().await;
    let (_, thread) = list_message(
        &store,
        1,
        "List-Unsubscribe: <mailto:old@example.test>\r\n",
        None,
        Presence::Fetched,
    )
    .await;
    let (_, same) = list_message(
        &store,
        2,
        "List-Unsubscribe: <mailto:new@example.test>\r\n",
        Some(thread),
        Presence::Fetched,
    )
    .await;
    // A later reply in the thread with no list headers does not hide the list's own mail.
    let (_, also) = list_message(&store, 3, "", Some(thread), Presence::Fetched).await;
    assert_eq!((thread, thread), (same, also), "fixture: one thread");

    let out = exercise(
        &store,
        &unsubscribe(*thread.as_uuid(), UnsubscribeStep::Show),
    )
    .await
    .unwrap();
    assert!(out.contains("new@example.test"), "{out}");
    assert!(!out.contains("old@example.test"), "{out}");
}

#[tokio::test]
async fn a_web_page_is_printed_and_nothing_is_sent() {
    let (store, _dir, _alias) = seeded().await;
    let (message, _) = list_message(
        &store,
        1,
        // One-click asked for, over http: never one-click, so only a page is left.
        "List-Unsubscribe: <http://example.test/leave?u=1>\r\n\
         List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n",
        None,
        Presence::Fetched,
    )
    .await;
    let out = exercise(
        &store,
        &unsubscribe(*message.as_uuid(), UnsubscribeStep::Act),
    )
    .await
    .unwrap();
    assert!(out.contains("does not open"), "{out}");
    assert!(out.contains("http://example.test/leave?u=1"), "{out}");
    assert!(drafts(&store).await.is_empty());
    assert!(queued(&store).await.is_empty());
}

#[tokio::test]
async fn a_message_that_offers_nothing_says_so() {
    let (store, _dir, _alias) = seeded().await;
    let (message, _) = list_message(&store, 1, "", None, Presence::Fetched).await;
    let err = exercise(
        &store,
        &unsubscribe(*message.as_uuid(), UnsubscribeStep::Act),
    )
    .await
    .expect_err("nothing to do is a failure");
    assert!(err.contains("no way to unsubscribe"), "{err}");
    let shown = exercise(
        &store,
        &unsubscribe(*message.as_uuid(), UnsubscribeStep::Show),
    )
    .await
    .unwrap();
    assert!(shown.contains("no way to unsubscribe"), "{shown}");
}

#[tokio::test]
async fn a_message_whose_body_has_not_arrived_asks_for_a_sync() {
    let (store, _dir, _alias) = seeded().await;
    let (message, _) = list_message(&store, 1, MAILTO, None, Presence::HeadersOnly).await;
    let err = exercise(
        &store,
        &unsubscribe(*message.as_uuid(), UnsubscribeStep::Show),
    )
    .await
    .expect_err("no bytes to read");
    assert!(err.contains("mailo sync"), "{err}");
}

#[tokio::test]
async fn an_unknown_id_is_named() {
    let (store, _dir, _alias) = seeded().await;
    let err = exercise(
        &store,
        &unsubscribe(uuid::Uuid::from_u128(42), UnsubscribeStep::Show),
    )
    .await
    .expect_err("nothing has that id");
    assert!(err.contains("neither a message nor a thread"), "{err}");
}

#[test]
fn the_command_line_reads_the_id_and_show() {
    let id = "00000000-0000-4000-8000-0000000000c1";
    let words = |w: &[&str]| w.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        crate::cli_mail::parse(&words(&["unsubscribe", id])).unwrap(),
        unsubscribe(id.parse().unwrap(), UnsubscribeStep::Act)
    );
    assert_eq!(
        crate::cli_mail::parse(&words(&["unsubscribe", id, "--show"])).unwrap(),
        unsubscribe(id.parse().unwrap(), UnsubscribeStep::Show)
    );
    for bad in [
        words(&["unsubscribe"]),
        words(&["unsubscribe", "nope"]),
        words(&["unsubscribe", id, "--now"]),
    ] {
        assert!(crate::cli_mail::parse(&bad).is_err(), "{bad:?}");
    }
}
