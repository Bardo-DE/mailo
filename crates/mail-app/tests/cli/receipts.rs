//! Read receipts from the command line: `show` says a message asks, `receipt` answers it.
//!
//! Every answer here is one the user typed. The window answers by itself only under the
//! `reading.read_receipts = "always"` setting (`ui::receipt`), never by default; under `"ask"` it
//! puts the question and answers as the person does.

use crate::store::acct_account;
use jiff::Timestamp;
use mail_app::cli;
use mail_core::Store;
use mail_domain::*;
use std::sync::Arc;

pub(crate) const ASKING: MessageId =
    MessageId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000c1"));

fn at(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
}

async fn exercise(store: &Arc<Store>, command: &cli::Command) -> Result<String, String> {
    cli::run(&crate::cli_mail::mail_at(store, at(100)), command).await
}

pub(crate) fn raw_asking(dnt: &str) -> Vec<u8> {
    format!(
        "Return-Path: <ada@example.test>\r\n\
         From: Ada <ada@example.test>\r\n\
         To: me@example.test\r\n\
         Subject: figures\r\n\
         Message-ID: <figures@example.test>\r\n\
         {dnt}\
         \r\n\
         Please confirm.\r\n"
    )
    .into_bytes()
}

/// A store with one account and identity, holding one message built from `raw` — or its
/// headers only when `raw` is `None`.
pub(crate) async fn seeded(raw: Option<Vec<u8>>) -> (Arc<Store>, tempfile::TempDir, ThreadId) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    mail_core::fixtures::seed::add(&store, &acct_account(), "me@example.test").await;
    mail_core::fixtures::seed::add_identity(
        &store,
        &acct_account(),
        "me@example.test",
        IsDefault::Default,
    )
    .await;
    mail_core::fixtures::seed::folders(&store, &acct_account(), &["INBOX"]).await;
    let blob =
        mail_core::fixtures::seed::put_blob(&store, raw.as_deref().unwrap_or(b"headers")).await;
    let thread = ThreadId::generate();
    let message = Message {
        id: ASKING,
        thread,
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("figures@example.test").unwrap()),
        date: at(0),
        from: Some(Address {
            name: Some("Ada".to_owned()),
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![Address {
            name: None,
            email: "me@example.test".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: "figures".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("figures@example.test"),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: match raw {
            Some(_) => Body::Present {
                text: Some("Please confirm.".to_owned()),
                raw: blob,
            },
            None => Body::Absent,
        },
        attachments: vec![],
    };
    mail_core::write::ingest(
        &store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: None,
            messages: vec![Fetched {
                remote: RemoteRef::Imap {
                    mailbox: "INBOX".to_owned(),
                    uidvalidity: 7,
                    uid: 42,
                },
                key: message.key.clone(),
                raw: blob,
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
    (Arc::new(store), dir, thread)
}

pub(crate) async fn queued(store: &Store) -> Vec<ProtoOp> {
    mail_core::fixtures::seed::outbox_ops(store, &acct_account()).await
}

/// What the message that asks has been answered, if it has.
async fn receipt_answer(store: &Store) -> Option<ReceiptAnswer> {
    let state = mail_core::fixtures::in_read!(store, |read| {
        let message = mail_core::read::message(&mut read, ASKING)
            .await
            .unwrap()
            .expect("the message is stored");
        mail_core::receipt::state(&mut read, &message)
            .await
            .unwrap()
    });
    match state {
        mail_logic::receipt::ReceiptState::Answered(answered) => Some(answered),
        _ => None,
    }
}

fn answer(message: MessageId, answer: ReceiptAnswer) -> cli::Command {
    cli::Command::Receipt { message, answer }
}

fn show(thread: ThreadId) -> cli::Command {
    cli::Command::Show { thread }
}

#[tokio::test]
async fn show_says_a_message_asks_and_how_to_answer() {
    let (store, _dir, thread) = seeded(Some(raw_asking(
        "Disposition-Notification-To: ada@example.test\r\n",
    )))
    .await;
    let out = exercise(&store, &show(thread)).await.unwrap();
    assert!(
        out.contains("asks for a read receipt, to ada@example.test"),
        "{out}"
    );
    assert!(out.contains(&format!("mailo receipt {ASKING}")), "{out}");
    assert!(!out.contains("careful"), "same domain: {out}");
    // Seeing it answers nothing.
    assert!(queued(&store).await.is_empty());
    assert_eq!(receipt_answer(&store).await, None);
}

#[tokio::test]
async fn show_warns_when_the_receipt_would_go_elsewhere() {
    let (store, _dir, thread) = seeded(Some(raw_asking(
        "Disposition-Notification-To: tracker@collector.test\r\n",
    )))
    .await;
    let out = exercise(&store, &show(thread)).await.unwrap();
    assert!(out.contains("careful"), "{out}");
    assert!(
        out.contains("ada@example.test"),
        "names the return path: {out}"
    );
}

#[tokio::test]
async fn sending_queues_the_receipt_and_mdnsent_and_asks_once() {
    let (store, _dir, thread) = seeded(Some(raw_asking(
        "Disposition-Notification-To: ada@example.test\r\n",
    )))
    .await;
    let out = exercise(&store, &answer(ASKING, ReceiptAnswer::Sent))
        .await
        .unwrap();
    assert!(
        out.contains("queued a read receipt to ada@example.test"),
        "{out}"
    );

    let ops = queued(&store).await;
    assert_eq!(ops.len(), 2, "{ops:?}");
    match &ops[0] {
        ProtoOp::Submit {
            raw,
            mail_from,
            rcpt_to,
            ..
        } => {
            assert_eq!(mail_from, "me@example.test");
            assert_eq!(rcpt_to, &vec!["ada@example.test".to_owned()]);
            let bytes = mail_core::fixtures::seed::blob_bytes(&store, raw).await;
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                text.contains("report-type=\"disposition-notification\""),
                "{text}"
            );
            assert!(text.contains("Original-Message-ID: <figures@example.test>"));
        }
        other => panic!("expected the receipt's submission first, got {other:?}"),
    }
    assert_eq!(
        ops[1],
        ProtoOp::SetKeyword {
            remotes: vec![RemoteRef::Imap {
                mailbox: "INBOX".to_owned(),
                uidvalidity: 7,
                uid: 42,
            }],
            keyword: Keyword::MdnSent,
            membership: mail_domain::Membership::In,
        }
    );
    assert_eq!(receipt_answer(&store).await, Some(ReceiptAnswer::Sent));

    let out = exercise(&store, &show(thread)).await.unwrap();
    assert!(out.contains("read receipt sent"), "{out}");
    assert!(!out.contains("asks for a read receipt"), "{out}");
    // Asked once: neither a second receipt nor a late decline.
    for again in [ReceiptAnswer::Sent, ReceiptAnswer::Declined] {
        assert!(exercise(&store, &answer(ASKING, again)).await.is_err());
    }
    assert_eq!(queued(&store).await.len(), 2);
}

#[tokio::test]
async fn declining_sends_nothing_but_still_settles_the_question() {
    let (store, _dir, thread) = seeded(Some(raw_asking(
        "Disposition-Notification-To: ada@example.test\r\n",
    )))
    .await;
    let out = exercise(&store, &answer(ASKING, ReceiptAnswer::Declined))
        .await
        .unwrap();
    assert!(out.contains("declined"), "{out}");
    let ops = queued(&store).await;
    assert!(
        !ops.iter().any(|op| matches!(op, ProtoOp::Submit { .. })),
        "{ops:?}"
    );
    // RFC 3503: `$MDNSent` for a declined receipt too, so other clients do not ask again.
    assert!(
        ops.iter().any(|op| matches!(
            op,
            ProtoOp::SetKeyword {
                keyword: Keyword::MdnSent,
                ..
            }
        )),
        "{ops:?}"
    );
    let out = exercise(&store, &show(thread)).await.unwrap();
    assert!(out.contains("read receipt declined"), "{out}");
    assert!(
        exercise(&store, &answer(ASKING, ReceiptAnswer::Sent))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_message_that_did_not_ask_is_not_answered() {
    let (store, _dir, thread) = seeded(Some(raw_asking(""))).await;
    let out = exercise(&store, &show(thread)).await.unwrap();
    assert!(!out.contains("receipt"), "{out}");
    let err = exercise(&store, &answer(ASKING, ReceiptAnswer::Sent))
        .await
        .unwrap_err();
    assert!(err.contains("did not ask"), "{err}");
    assert!(queued(&store).await.is_empty());
}

#[tokio::test]
async fn headers_alone_cannot_say_whether_a_message_asks() {
    let (store, _dir, _) = seeded(None).await;
    let err = exercise(&store, &answer(ASKING, ReceiptAnswer::Sent))
        .await
        .unwrap_err();
    assert!(err.contains("mailo sync"), "{err}");
    assert_eq!(receipt_answer(&store).await, None);
}

#[test]
fn the_receipt_command_parses() {
    let args = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        crate::cli_mail::parse(&args(&["receipt", &ASKING.to_string()])),
        Ok(answer(ASKING, ReceiptAnswer::Sent))
    );
    assert_eq!(
        crate::cli_mail::parse(&args(&["receipt", &ASKING.to_string(), "--decline"])),
        Ok(answer(ASKING, ReceiptAnswer::Declined))
    );
    for bad in [
        args(&["receipt"]),
        args(&["receipt", "not-a-uuid"]),
        args(&["receipt", &ASKING.to_string(), "--deny"]),
        args(&["receipt", &ASKING.to_string(), "--decline", "extra"]),
    ] {
        assert!(crate::cli_mail::parse(&bad).is_err(), "{bad:?}");
    }
}
