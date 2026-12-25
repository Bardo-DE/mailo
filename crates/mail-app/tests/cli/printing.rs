//! `mailo print`: which messages an id names, where the document goes, and what it is called.
//!
//! What the document says is `mail-logic/tests/reader/print.rs`. This is the half that reads the store
//! and writes files.

use crate::store::acct_account;
use jiff::Timestamp;
use mail_app::cli::{self as cli, Command, PrintTo};
use mail_core::Store;
use mail_domain::*;
use mail_logic::reader::Pages;
use std::sync::Arc;

fn at(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
}

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

async fn exercise(store: &Arc<Store>, command: &Command) -> Result<String, String> {
    cli::run(&crate::cli_mail::mail_at(store, at(10_000)), command).await
}

async fn seeded() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    let plan = mail_domain::presets::manual_pop3(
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
    mail_core::fixtures::seed::add_planned(&store, &acct_account(), &plan, None).await;
    mail_core::fixtures::seed::folders(&store, &acct_account(), &["INBOX"]).await;
    (Arc::new(store), dir)
}

/// Store a message saying `text`, in `thread` or a new one. Returns its id and thread.
async fn stored(
    store: &Store,
    n: i64,
    subject: &str,
    text: &str,
    thread: Option<ThreadId>,
) -> (MessageId, ThreadId) {
    let rfc_id = format!("m{n}@example.test");
    let raw_bytes = format!(
        "From: sender{n}@example.test\r\nTo: me@example.test\r\nSubject: {subject}\r\n\
         Message-ID: <{rfc_id}>\r\n\r\n{text}\r\n"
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
            name: None,
            email: format!("sender{n}@example.test").parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![Address {
            name: None,
            email: "me@example.test".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: subject.to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&rfc_id),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some(text.to_owned()),
            raw,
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

fn print(target: uuid::Uuid, out: Option<PrintTo>) -> Command {
    Command::Print {
        target,
        out,
        pages: Pages::Flow,
    }
}

#[test]
fn print_parses_its_id_and_options_in_any_order() {
    let id = "00000000-0000-4000-8000-000000000001";
    let target: uuid::Uuid = id.parse().unwrap();
    assert_eq!(
        crate::cli_mail::parse(&args(&["print", id])).unwrap(),
        print(target, None)
    );
    assert_eq!(
        crate::cli_mail::parse(&args(&["print", id, "--page-per-message", "--out", "-"])).unwrap(),
        Command::Print {
            target,
            out: Some(PrintTo::Stdout),
            pages: Pages::PerMessage,
        }
    );
    assert_eq!(
        crate::cli_mail::parse(&args(&["print", id, "--out", "lunch.html"])).unwrap(),
        print(target, Some(PrintTo::File("lunch.html".into())))
    );
    assert!(crate::cli_mail::parse(&args(&["print"])).is_err());
    assert!(crate::cli_mail::parse(&args(&["print", "nope"])).is_err());
    assert!(crate::cli_mail::parse(&args(&["print", id, "--out"])).is_err());
    assert!(crate::cli_mail::parse(&args(&["print", id, "--landscape"])).is_err());
}

#[tokio::test]
async fn a_thread_id_prints_every_message_oldest_first() {
    let (store, _dir) = seeded().await;
    // Stored out of order: the printout is ordered by date, not by arrival.
    let (_, thread) = stored(&store, 30, "Plan", "second reply", None).await;
    stored(&store, 10, "Plan", "the first word", Some(thread)).await;
    stored(&store, 20, "Re: Plan", "a reply", Some(thread)).await;
    let messages =
        mail_core::fixtures::in_read!(store, |read| mail_core::read::thread(&mut read, thread)
            .await
            .unwrap()
            .expect("the thread was ingested")
            .messages
            .len());
    assert_eq!(messages, 3, "the three share a thread");

    let html = exercise(&store, &print(*thread.as_uuid(), Some(PrintTo::Stdout)))
        .await
        .unwrap();
    assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
    let first = html.find("the first word").unwrap();
    let second = html.find("a reply").unwrap();
    let third = html.find("second reply").unwrap();
    assert!(first < second && second < third, "{html}");
    assert_eq!(html.matches("<article").count(), 3);
}

#[tokio::test]
async fn a_message_id_prints_that_message_alone() {
    let (store, _dir) = seeded().await;
    let (message, thread) = stored(&store, 10, "Plan", "the first word", None).await;
    stored(&store, 20, "Re: Plan", "a reply", Some(thread)).await;

    let html = exercise(&store, &print(*message.as_uuid(), None))
        .await
        .unwrap();
    assert_eq!(html.matches("<article").count(), 1);
    assert!(html.contains("the first word") && !html.contains("a reply"));
}

#[tokio::test]
async fn an_unknown_id_is_an_error_that_says_so() {
    let (store, _dir) = seeded().await;
    let err = exercise(&store, &print(uuid::Uuid::new_v4(), Some(PrintTo::Stdout)))
        .await
        .unwrap_err();
    assert!(err.contains("neither a message nor a thread"), "{err}");
}

#[tokio::test]
async fn printing_into_a_directory_names_the_file_from_the_subject_and_never_overwrites() {
    let (store, _dir) = seeded().await;
    let (message, _) = stored(&store, 10, "Q3/Q4 figures", "numbers", None).await;
    let out = tempfile::tempdir().unwrap();
    let into = PrintTo::Into(out.path().to_owned());

    let said = exercise(&store, &print(*message.as_uuid(), Some(into.clone())))
        .await
        .unwrap();
    let first = out.path().join("Q3-Q4 figures.html");
    assert_eq!(said, format!("wrote {}\n", first.display()));
    assert!(std::fs::read_to_string(&first).unwrap().contains("numbers"));

    std::fs::write(&first, "mine").unwrap();
    let said = exercise(&store, &print(*message.as_uuid(), Some(into)))
        .await
        .unwrap();
    let second = out.path().join("Q3-Q4 figures (2).html");
    assert_eq!(said, format!("wrote {}\n", second.display()));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "mine");
    assert!(
        std::fs::read_to_string(&second)
            .unwrap()
            .contains("numbers")
    );
}

#[tokio::test]
async fn out_writes_the_file_it_names() {
    let (store, _dir) = seeded().await;
    let (message, _) = stored(&store, 10, "Plan", "the first word", None).await;
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("chosen.html");

    let said = exercise(
        &store,
        &print(*message.as_uuid(), Some(PrintTo::File(path.clone()))),
    )
    .await
    .unwrap();
    assert_eq!(said, format!("wrote {}\n", path.display()));
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("the first word")
    );
}

#[test]
fn a_subject_cannot_choose_where_its_file_goes() {
    use mail_core::html_document::file_name;
    assert_eq!(file_name("Lunch", "html"), "Lunch.html");
    assert_eq!(
        file_name("../../.ssh/authorized_keys", "html"),
        "-..-.ssh-authorized_keys.html"
    );
    assert_eq!(file_name("..\\..\\evil", "html"), "-..-evil.html");
    assert_eq!(file_name("", "html"), "message.html");
    assert_eq!(file_name("  ..  ", "html"), "message.html");
    assert_eq!(file_name("line\nbreak\u{0}", "html"), "linebreak.html");
    let long = file_name(&"é".repeat(400), "html");
    assert!(long.len() <= 255 && long.ends_with(".html"), "{long}");
    for name in [
        file_name("../../x", "html"),
        file_name("/etc/passwd", "html"),
        long,
    ] {
        assert!(!name.contains('/') && !name.contains('\\'), "{name}");
        assert_ne!(name, "..");
    }
}
